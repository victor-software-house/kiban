import { describe, expect, it } from 'bun:test';
import { formatCloneUriString, parseCloneUriString } from '@/cloneUri';

describe('kiban-clone URI codec', () => {
	it('round-trips clone document references preserving file extension', () => {
		const uri = formatCloneUriString({
			fingerprint: 'rust:deadbeef1234',
			siteIndex: 1,
			fileName: 'crates/cli/src/billing.rs',
			contextLines: 5,
			folderUri: 'file:///Users/dev/My%20Repo',
		});
		expect(uri).toStartWith('kiban-clone://clone/1/billing.rs?');

		const parsed = parseCloneUriString(uri);
		expect(parsed).toEqual({
			fingerprint: 'rust:deadbeef1234',
			siteIndex: 1,
			fileName: 'billing.rs',
			contextLines: 5,
			folderUri: 'file:///Users/dev/My%20Repo',
		});

		// Match how the host encodes the query.
		const url = new URL(uri);
		const decodedQuery = decodeURIComponent(url.search.slice(1));
		const vscodeRoundTripped = `${url.protocol}//${url.host}${url.pathname}?${encodeURIComponent(decodedQuery)}`;
		expect(parseCloneUriString(vscodeRoundTripped)).toEqual(parsed);
	});

	it('clamps context lines and rejects invalid schemes or malformed payloads', () => {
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
		expect(parseCloneUriString('kiban-clone://clone/0/foo.ts')).toBeNull();
		expect(parseCloneUriString('kiban-clone://clone/0/foo.ts?not-json')).toBeNull();
		expect(parseCloneUriString('kiban-clone://clone/0/foo.ts?%7B%22fp%22%3A%22a%22%7D')).toBeNull();
		expect(parseCloneUriString('not a uri')).toBeNull();
	});
});
