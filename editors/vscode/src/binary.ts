import { execFile } from 'node:child_process';
import { createHash } from 'node:crypto';
import { accessSync, chmodSync, constants, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { delimiter, join } from 'node:path';
import { promisify } from 'node:util';
import type { AutoDownloadPolicy } from '@/config';

const execFileAsync = promisify(execFile);

export const GITHUB_RELEASES_BASE =
	'https://github.com/victor-software-house/kiban/releases/download';

export type BinarySource = 'setting' | 'mise' | 'path' | 'managed';

export interface ResolvedBinary {
	executablePath: string;
	source: BinarySource;
}

export interface BinaryResolveOptions {
	configuredPath: string;
	workspaceDir: string;
	globalStorageDir: string;
	extensionVersion: string;
	autoDownload: AutoDownloadPolicy;
	confirmDownload: (tag: string, targetDir: string) => Promise<boolean>;
}

export interface BinaryDiscoveryDeps {
	platform: NodeJS.Platform;
	arch: string;
	homeDir: string;
	envPath: string;
	isExecutable: (filePath: string) => boolean;
	runCommand: (cmd: string, args: readonly string[], cwd: string) => Promise<string | null>;
	fetchBytes: (url: string) => Promise<Uint8Array>;
	extractTarGz: (archivePath: string, destDir: string) => Promise<void>;
	writeFile: (filePath: string, bytes: Uint8Array) => void;
	mkdir: (dirPath: string) => void;
	chmodExec: (filePath: string) => void;
	removeFile: (filePath: string) => void;
}

/** Checks whether a file exists and has execute permissions. */
export function defaultIsExecutable(filePath: string): boolean {
	try {
		accessSync(filePath, constants.X_OK);
		return true;
	} catch {
		return false;
	}
}

async function defaultRunCommand(
	cmd: string,
	args: readonly string[],
	cwd: string,
): Promise<string | null> {
	try {
		const { stdout } = await execFileAsync(cmd, [...args], {
			cwd,
			timeout: 5_000,
			encoding: 'utf8',
		});
		const trimmed = stdout.trim();
		return trimmed.length > 0 ? trimmed : null;
	} catch {
		return null;
	}
}

async function defaultFetchBytes(url: string): Promise<Uint8Array> {
	const resp = await fetch(url, { redirect: 'follow' });
	if (!resp.ok) {
		throw new Error(`download failed (${resp.status}) for ${url}`);
	}
	return new Uint8Array(await resp.arrayBuffer());
}

async function defaultExtractTarGz(archivePath: string, destDir: string): Promise<void> {
	await execFileAsync('tar', ['-xzf', archivePath, '-C', destDir], { timeout: 30_000 });
}

export function createDefaultBinaryDeps(): BinaryDiscoveryDeps {
	return {
		platform: process.platform,
		arch: process.arch,
		homeDir: homedir(),
		envPath: process.env.PATH ?? '',
		isExecutable: defaultIsExecutable,
		runCommand: defaultRunCommand,
		fetchBytes: defaultFetchBytes,
		extractTarGz: defaultExtractTarGz,
		writeFile: (filePath, bytes) => writeFileSync(filePath, bytes),
		mkdir: (dirPath) => mkdirSync(dirPath, { recursive: true }),
		chmodExec: (filePath) => chmodSync(filePath, 0o755),
		removeFile: (filePath) => rmSync(filePath, { force: true }),
	};
}

/** Maps Node platform and architecture to the release archive suffix. */
export function releaseTargetForHost(platform: NodeJS.Platform, arch: string): string | null {
	switch (`${platform}:${arch}`) {
		case 'darwin:arm64':
			return 'macos_arm64';
		case 'linux:x64':
			return 'linux_x64';
		case 'linux:arm64':
			return 'linux_arm64';
		default:
			return null;
	}
}

/** Computes lowercase hex SHA-256 of `bytes`. */
export function computeSha256Hex(bytes: Uint8Array): string {
	return createHash('sha256').update(bytes).digest('hex');
}

/** Parses a `sha256sum`-format checksum manifest (`<hex>  <filename>`). */
export function findExpectedSha256(checksumText: string, assetName: string): string | null {
	for (const rawLine of checksumText.split(/\r?\n/)) {
		const trimmed = rawLine.trim();
		if (trimmed.length === 0) {
			continue;
		}
		const match = /^([0-9a-fA-F]{64})\s+\*?(.+)$/.exec(trimmed);
		if (!match) {
			continue;
		}
		const digest = match[1];
		const name = match[2]?.trim();
		if (digest && name === assetName) {
			return digest.toLowerCase();
		}
	}
	return null;
}

function findOnSearchDirs(
	binaryName: string,
	dirs: readonly string[],
	isExecutable: (filePath: string) => boolean,
): string | null {
	for (const dir of dirs) {
		if (dir.length === 0) {
			continue;
		}
		const candidate = join(dir, binaryName);
		if (isExecutable(candidate)) {
			return candidate;
		}
	}
	return null;
}

function buildStandardSearchDirs(envPath: string, homeDir: string): string[] {
	const fromEnv = envPath.split(delimiter).filter((seg) => seg.length > 0);
	const fallbacks = [
		join(homeDir, '.local', 'bin'),
		join(homeDir, '.cargo', 'bin'),
		'/opt/homebrew/bin',
		'/usr/local/bin',
	];
	const seen = new Set<string>();
	const ordered: string[] = [];
	for (const dir of [...fromEnv, ...fallbacks]) {
		if (!seen.has(dir)) {
			seen.add(dir);
			ordered.push(dir);
		}
	}
	return ordered;
}

async function resolveViaMise(
	workspaceDir: string,
	searchDirs: readonly string[],
	deps: BinaryDiscoveryDeps,
): Promise<string | null> {
	const miseBin = findOnSearchDirs('mise', searchDirs, deps.isExecutable);
	if (!miseBin) {
		return null;
	}
	const resolved = await deps.runCommand(miseBin, ['which', 'kiban'], workspaceDir);
	if (!resolved || !deps.isExecutable(resolved)) {
		return null;
	}
	return resolved;
}

/** Normalizes a version string into a `v`-prefixed release tag. */
export function normalizeVersionTag(version: string): string {
	return version.startsWith('v') ? version : `v${version}`;
}

/** Downloads and SHA-256 checks a `kiban` release into a versioned folder. */
export async function downloadVerifiedBinary(
	version: string,
	globalStorageDir: string,
	deps: BinaryDiscoveryDeps,
): Promise<ResolvedBinary> {
	const target = releaseTargetForHost(deps.platform, deps.arch);
	if (!target) {
		throw new Error(`no prebuilt kiban release for ${deps.platform}/${deps.arch}`);
	}
	const tag = normalizeVersionTag(version);
	const assetName = `kiban_${tag}_${target}.tar.gz`;
	const archiveUrl = `${GITHUB_RELEASES_BASE}/${tag}/${assetName}`;
	const checksumUrl = `${GITHUB_RELEASES_BASE}/${tag}/checksums.txt`;

	const [archiveBytes, checksumBytes] = await Promise.all([
		deps.fetchBytes(archiveUrl),
		deps.fetchBytes(checksumUrl),
	]);
	const checksumText = new TextDecoder().decode(checksumBytes);
	const expectedHex = findExpectedSha256(checksumText, assetName);
	if (!expectedHex) {
		throw new Error(`checksums.txt did not contain an entry for ${assetName}`);
	}
	const actualHex = computeSha256Hex(archiveBytes);
	if (actualHex !== expectedHex) {
		throw new Error(`SHA-256 mismatch for ${assetName}: expected ${expectedHex}, got ${actualHex}`);
	}

	const binDir = join(globalStorageDir, 'bin', tag);
	const archivePath = join(binDir, assetName);
	const installedPath = join(binDir, 'kiban');
	deps.mkdir(binDir);
	deps.writeFile(archivePath, archiveBytes);
	try {
		await deps.extractTarGz(archivePath, binDir);
	} finally {
		deps.removeFile(archivePath);
	}
	deps.chmodExec(installedPath);
	if (!deps.isExecutable(installedPath)) {
		throw new Error(`extracted archive did not yield executable ${installedPath}`);
	}
	return { executablePath: installedPath, source: 'managed' };
}

/** Finds `kiban` via settings, mise, search directories, or a release download. */
export async function resolveKibanBinary(
	options: BinaryResolveOptions,
	deps: BinaryDiscoveryDeps = createDefaultBinaryDeps(),
): Promise<ResolvedBinary | null> {
	const explicit = options.configuredPath.trim();
	if (explicit.length > 0) {
		if (!deps.isExecutable(explicit)) {
			throw new Error(`configured kiban.path is not executable: ${explicit}`);
		}
		return { executablePath: explicit, source: 'setting' };
	}

	const searchDirs = buildStandardSearchDirs(deps.envPath, deps.homeDir);
	const fromMise = await resolveViaMise(options.workspaceDir, searchDirs, deps);
	if (fromMise) {
		return { executablePath: fromMise, source: 'mise' };
	}

	const fromPath = findOnSearchDirs('kiban', searchDirs, deps.isExecutable);
	if (fromPath) {
		return { executablePath: fromPath, source: 'path' };
	}

	const tag = normalizeVersionTag(options.extensionVersion);
	const managedDir = join(options.globalStorageDir, 'bin', tag);
	const managedPath = join(managedDir, 'kiban');
	if (deps.isExecutable(managedPath)) {
		return { executablePath: managedPath, source: 'managed' };
	}

	switch (options.autoDownload) {
		case 'never':
			return null;
		case 'prompt': {
			const approved = await options.confirmDownload(tag, managedDir);
			if (!approved) {
				return null;
			}
			return downloadVerifiedBinary(options.extensionVersion, options.globalStorageDir, deps);
		}
		case 'always':
			return downloadVerifiedBinary(options.extensionVersion, options.globalStorageDir, deps);
	}
}
