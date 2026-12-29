import { describe, expect, it } from 'bun:test';
import { formatCloneUriString, parseCloneUriString } from '@/cloneUri';

describe('kiban-clone URI codec', () => {
	it('round-trips clone document references preserving file extension', () => {
		const uri = formatCloneUriString({
			fingerprint: 'rust:deadbeef1234',
			siteIndex: 1,
			fileName: 'crates/cli/src/billing.rs',
			contextLines: 5,
			folderUri: 'file:///repo',
		});
		expect(uri).toStartWith('kiban-clone://');
		expect(uri).toContain('/1/billing.rs?');

		const parsed = parseCloneUriString(uri);
		expect(parsed).toEqual({
			fingerprint: 'rust:deadbeef1234',
			siteIndex: 1,
			fileName: 'billing.rs',
			contextLines: 5,
			folderUri: 'file:///repo',
		});
	});

	it('clamps context lines and rejects invalid schemes or missing folder params', () => {
		const clamped = parseCloneUriString(
			formatCloneUriString({
				fingerprint: 'ts:abcd',
				siteIndex: 0,
				fileName: 'foo.ts',
				contextLines: 999,
				folderUri: 'file:///repo',
			}),
		);
		expect(clamped?.contextLines).toBe(50);

		expect(parseCloneUriString('file:///repo/foo.ts')).toBeNull();
		expect(parseCloneUriString('kiban-clone://fp/0/foo.ts')).toBeNull();
		expect(parseCloneUriString('not a uri')).toBeNull();
	});
});
