import { basename } from 'node:path';

export const KIBAN_CLONE_SCHEME = 'kiban-clone';

export interface CloneDocumentRef {
	fingerprint: string;
	siteIndex: number;
	fileName: string;
	contextLines: number;
	folderUri: string;
}

/** Builds a `kiban-clone://` URI string keeping the source file extension. */
export function formatCloneUriString(ref: CloneDocumentRef): string {
	const encodedFp = encodeURIComponent(ref.fingerprint);
	const safeName = encodeURIComponent(basename(ref.fileName));
	const params = new URLSearchParams({
		ctx: String(Math.max(0, Math.min(50, Math.trunc(ref.contextLines)))),
		folder: ref.folderUri,
	});
	return `${KIBAN_CLONE_SCHEME}://${encodedFp}/${ref.siteIndex}/${safeName}?${params.toString()}`;
}

/** Parses a `kiban-clone://` URI back into a [`CloneDocumentRef`]. */
export function parseCloneUriString(rawUri: string): CloneDocumentRef | null {
	let parsed: URL;
	try {
		parsed = new URL(rawUri);
	} catch {
		return null;
	}
	if (parsed.protocol !== `${KIBAN_CLONE_SCHEME}:`) {
		return null;
	}
	const fingerprint = decodeURIComponent(parsed.hostname);
	const segments = parsed.pathname.split('/').filter((seg) => seg.length > 0);
	const rawIndex = segments[0];
	const rawName = segments[1];
	if (!fingerprint || !rawIndex || !rawName) {
		return null;
	}
	const siteIndex = Number.parseInt(rawIndex, 10);
	if (!Number.isInteger(siteIndex) || siteIndex < 0) {
		return null;
	}
	const rawCtx = parsed.searchParams.get('ctx');
	const parsedCtx = rawCtx === null ? 3 : Number.parseInt(rawCtx, 10);
	const contextLines = Number.isInteger(parsedCtx) ? Math.max(0, Math.min(50, parsedCtx)) : 3;
	const folderUri = parsed.searchParams.get('folder') ?? '';
	if (folderUri.length === 0) {
		return null;
	}
	return {
		fingerprint,
		siteIndex,
		fileName: decodeURIComponent(rawName),
		contextLines,
		folderUri,
	};
}
