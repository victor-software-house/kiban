import { describe, expect, it } from 'bun:test';
import {
	type BinaryDiscoveryDeps,
	computeSha256Hex,
	findExpectedSha256InPackslip,
	releaseAssetName,
	releaseTargetForHost,
	resolveKibanBinary,
} from '@/binary';

function makePackslipBundle(
	subjects: readonly { name: string; sha256: string }[],
	tag = 'v0.1.0-rc.11',
	repo = 'https://github.com/victor-software-house/kiban',
): string {
	const statement = {
		_type: 'https://in-toto.io/Statement/v1',
		predicateType: 'https://packslip.dev/release/v1',
		predicate: {
			source: { repo, tag },
		},
		subject: subjects.map((item) => ({
			name: item.name,
			digest: { sha256: item.sha256 },
		})),
	};
	const payload = Buffer.from(JSON.stringify(statement), 'utf8').toString('base64');
	return JSON.stringify({
		mediaType: 'application/vnd.dev.sigstore.bundle.v0.3+json',
		dsseEnvelope: {
			payloadType: 'application/vnd.in-toto+json',
			payload,
		},
	});
}

function createFakeDeps(overrides: Partial<BinaryDiscoveryDeps> = {}): BinaryDiscoveryDeps {
	return {
		platform: 'darwin',
		arch: 'arm64',
		homeDir: '/Users/dev',
		envPath: '/usr/bin:/bin',
		isExecutable: () => false,
		runCommand: async () => null,
		fetchBytes: async () => new Uint8Array(),
		extractTarGz: async () => undefined,
		writeFile: () => undefined,
		mkdir: () => undefined,
		chmodExec: () => undefined,
		removeFile: () => undefined,
		...overrides,
	};
}

describe('binary discovery and SHA-256 verification', () => {
	it('maps supported host targets and release archive names cleanly', () => {
		expect(releaseTargetForHost('darwin', 'arm64')).toBe('macos_arm64');
		expect(releaseTargetForHost('linux', 'x64')).toBe('linux_x64');
		expect(releaseTargetForHost('linux', 'arm64')).toBe('linux_arm64');
		expect(releaseTargetForHost('win32', 'x64')).toBeNull();
		expect(releaseAssetName('0.1.0-rc.11', 'macos_arm64')).toBe(
			'kiban_0.1.0-rc.11_macos_arm64.tar.gz',
		);
		expect(releaseAssetName('v0.1.0-rc.11', 'linux_x64')).toBe(
			'kiban_0.1.0-rc.11_linux_x64.tar.gz',
		);
	});

	it('extracts SHA-256 digests from packslip.sigstore.json bundles', () => {
		const digest = 'A'.repeat(64);
		const bundle = makePackslipBundle([
			{ name: 'kiban_0.1.0-rc.11_macos_arm64.tar.gz', sha256: digest },
			{ name: 'kiban_0.1.0-rc.11_linux_x64.tar.gz', sha256: 'b'.repeat(64) },
		]);
		expect(
			findExpectedSha256InPackslip(bundle, 'kiban_0.1.0-rc.11_macos_arm64.tar.gz', 'v0.1.0-rc.11'),
		).toBe('a'.repeat(64));
		expect(
			findExpectedSha256InPackslip(bundle, 'kiban_0.1.0-rc.11_linux_x64.tar.gz', 'v0.1.0-rc.11'),
		).toBe('b'.repeat(64));
		expect(findExpectedSha256InPackslip(bundle, 'missing.tar.gz', 'v0.1.0-rc.11')).toBeNull();
		expect(
			findExpectedSha256InPackslip(bundle, 'kiban_0.1.0-rc.11_macos_arm64.tar.gz', 'v0.1.0-rc.12'),
		).toBeNull();
		const wrongRepo = makePackslipBundle(
			[{ name: 'kiban_0.1.0-rc.11_macos_arm64.tar.gz', sha256: digest }],
			'v0.1.0-rc.11',
			'https://github.com/untrusted/kiban',
		);
		expect(
			findExpectedSha256InPackslip(
				wrongRepo,
				'kiban_0.1.0-rc.11_macos_arm64.tar.gz',
				'v0.1.0-rc.11',
			),
		).toBeNull();
		expect(
			findExpectedSha256InPackslip(
				'not-json',
				'kiban_0.1.0-rc.11_macos_arm64.tar.gz',
				'v0.1.0-rc.11',
			),
		).toBeNull();
		expect(
			findExpectedSha256InPackslip(
				JSON.stringify({ dsseEnvelope: { payloadType: 'text/plain', payload: 'e30=' } }),
				'kiban_0.1.0-rc.11_macos_arm64.tar.gz',
				'v0.1.0-rc.11',
			),
		).toBeNull();
	});

	it('prefers explicit kiban.path over everything else', async () => {
		const resolved = await resolveKibanBinary(
			{
				configuredPath: '/custom/kiban',
				workspaceDir: '/repo',
				globalStorageDir: '/store',
				extensionVersion: '0.1.0-rc.11',
				autoDownload: 'never',
				confirmDownload: async () => false,
			},
			createFakeDeps({ isExecutable: (p) => p === '/custom/kiban' }),
		);
		expect(resolved).toEqual({ executablePath: '/custom/kiban', source: 'setting' });
	});

	it('discovers kiban via mise when available and falls back smoothly when mise is absent', async () => {
		const withMise = await resolveKibanBinary(
			{
				configuredPath: '',
				workspaceDir: '/repo',
				globalStorageDir: '/store',
				extensionVersion: '0.1.0-rc.11',
				autoDownload: 'never',
				confirmDownload: async () => false,
			},
			createFakeDeps({
				envPath: '/opt/homebrew/bin:/usr/bin',
				isExecutable: (p) =>
					p === '/opt/homebrew/bin/mise' || p === '/mise/installs/kiban/0.1.0/kiban',
				runCommand: async (cmd, args) =>
					cmd === '/opt/homebrew/bin/mise' && args[0] === 'which'
						? '/mise/installs/kiban/0.1.0/kiban'
						: null,
			}),
		);
		expect(withMise).toEqual({
			executablePath: '/mise/installs/kiban/0.1.0/kiban',
			source: 'mise',
		});

		const withoutMise = await resolveKibanBinary(
			{
				configuredPath: '',
				workspaceDir: '/repo',
				globalStorageDir: '/store',
				extensionVersion: '0.1.0-rc.11',
				autoDownload: 'never',
				confirmDownload: async () => false,
			},
			createFakeDeps({
				isExecutable: (p) => p === '/Users/dev/.cargo/bin/kiban',
			}),
		);
		expect(withoutMise).toEqual({
			executablePath: '/Users/dev/.cargo/bin/kiban',
			source: 'path',
		});
	});

	it('downloads and verifies SHA-256 via packslip.sigstore.json and rejects tampered bytes', async () => {
		const payload = new TextEncoder().encode('fake-tar-gz-bytes');
		const goodHash = computeSha256Hex(payload);
		const manifestBytes = new TextEncoder().encode(
			makePackslipBundle([{ name: 'kiban_0.1.0-rc.11_macos_arm64.tar.gz', sha256: goodHash }]),
		);
		const fetchedUrls: string[] = [];
		let extracted = false;
		const okResult = await resolveKibanBinary(
			{
				configuredPath: '',
				workspaceDir: '/repo',
				globalStorageDir: '/store',
				extensionVersion: '0.1.0-rc.11',
				autoDownload: 'prompt',
				confirmDownload: async () => true,
			},
			createFakeDeps({
				isExecutable: (p) => extracted && p === '/store/bin/v0.1.0-rc.11/kiban',
				fetchBytes: async (url) => {
					fetchedUrls.push(url);
					return url.endsWith('packslip.sigstore.json') ? manifestBytes : payload;
				},
				extractTarGz: async () => {
					extracted = true;
				},
			}),
		);
		expect(okResult).toEqual({
			executablePath: '/store/bin/v0.1.0-rc.11/kiban',
			source: 'managed',
		});
		expect(fetchedUrls).toContain(
			'https://github.com/victor-software-house/kiban/releases/download/v0.1.0-rc.11/kiban_0.1.0-rc.11_macos_arm64.tar.gz',
		);
		expect(fetchedUrls).toContain(
			'https://github.com/victor-software-house/kiban/releases/download/v0.1.0-rc.11/packslip.sigstore.json',
		);

		const staleSkipped = await resolveKibanBinary(
			{
				configuredPath: '',
				workspaceDir: '/repo',
				globalStorageDir: '/store',
				extensionVersion: '0.1.0-rc.12',
				autoDownload: 'never',
				confirmDownload: async () => false,
			},
			createFakeDeps({
				isExecutable: (p) => p === '/store/bin/v0.1.0-rc.11/kiban',
			}),
		);
		expect(staleSkipped).toBeNull();

		const tampered = new TextEncoder().encode('tampered-bytes');
		await expect(
			resolveKibanBinary(
				{
					configuredPath: '',
					workspaceDir: '/repo',
					globalStorageDir: '/store',
					extensionVersion: '0.1.0-rc.11',
					autoDownload: 'always',
					confirmDownload: async () => true,
				},
				createFakeDeps({
					fetchBytes: async (url) =>
						url.endsWith('packslip.sigstore.json') ? manifestBytes : tampered,
				}),
			),
		).rejects.toThrow('SHA-256 mismatch');
	});
});
