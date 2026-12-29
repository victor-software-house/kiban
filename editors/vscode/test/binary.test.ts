import { describe, expect, it } from 'bun:test';
import {
	type BinaryDiscoveryDeps,
	computeSha256Hex,
	findExpectedSha256,
	releaseTargetForHost,
	resolveKibanBinary,
} from '@/binary';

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
	it('maps supported host targets cleanly', () => {
		expect(releaseTargetForHost('darwin', 'arm64')).toBe('macos_arm64');
		expect(releaseTargetForHost('linux', 'x64')).toBe('linux_x64');
		expect(releaseTargetForHost('linux', 'arm64')).toBe('linux_arm64');
		expect(releaseTargetForHost('win32', 'x64')).toBeNull();
	});

	it('parses checksums.txt entries including optional binary asterisk', () => {
		const digest = 'a'.repeat(64);
		const manifest = `${digest}  kiban_v0.1.0-rc.10_macos_arm64.tar.gz\n${'b'.repeat(64)} *kiban_v0.1.0-rc.10_linux_x64.tar.gz\n`;
		expect(findExpectedSha256(manifest, 'kiban_v0.1.0-rc.10_macos_arm64.tar.gz')).toBe(digest);
		expect(findExpectedSha256(manifest, 'kiban_v0.1.0-rc.10_linux_x64.tar.gz')).toBe(
			'b'.repeat(64),
		);
		expect(findExpectedSha256(manifest, 'missing.tar.gz')).toBeNull();
	});

	it('prefers explicit kiban.path over everything else', async () => {
		const resolved = await resolveKibanBinary(
			{
				configuredPath: '/custom/kiban',
				workspaceDir: '/repo',
				globalStorageDir: '/store',
				extensionVersion: '0.1.0-rc.10',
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
				extensionVersion: '0.1.0-rc.10',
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
				extensionVersion: '0.1.0-rc.10',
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

	it('downloads and verifies SHA-256 when autoDownload is enabled and rejects tampered bytes', async () => {
		const payload = new TextEncoder().encode('fake-tar-gz-bytes');
		const goodHash = computeSha256Hex(payload);
		const manifestBytes = new TextEncoder().encode(
			`${goodHash}  kiban_v0.1.0-rc.10_macos_arm64.tar.gz\n`,
		);
		let extracted = false;
		const okResult = await resolveKibanBinary(
			{
				configuredPath: '',
				workspaceDir: '/repo',
				globalStorageDir: '/store',
				extensionVersion: '0.1.0-rc.10',
				autoDownload: 'prompt',
				confirmDownload: async () => true,
			},
			createFakeDeps({
				isExecutable: (p) => extracted && p === '/store/bin/v0.1.0-rc.10/kiban',
				fetchBytes: async (url) => (url.endsWith('checksums.txt') ? manifestBytes : payload),
				extractTarGz: async () => {
					extracted = true;
				},
			}),
		);
		expect(okResult).toEqual({
			executablePath: '/store/bin/v0.1.0-rc.10/kiban',
			source: 'managed',
		});

		const staleSkipped = await resolveKibanBinary(
			{
				configuredPath: '',
				workspaceDir: '/repo',
				globalStorageDir: '/store',
				extensionVersion: '0.1.0-rc.11',
				autoDownload: 'never',
				confirmDownload: async () => false,
			},
			createFakeDeps({
				isExecutable: (p) => p === '/store/bin/v0.1.0-rc.10/kiban',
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
					extensionVersion: '0.1.0-rc.10',
					autoDownload: 'always',
					confirmDownload: async () => true,
				},
				createFakeDeps({
					fetchBytes: async (url) => (url.endsWith('checksums.txt') ? manifestBytes : tampered),
				}),
			),
		).rejects.toThrow('SHA-256 mismatch');
	});
});
