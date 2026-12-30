import { basename } from 'node:path';
import * as z from 'zod';

export const KIBAN_CLONE_SCHEME = 'kiban-clone';

export interface CloneDocumentRef {
	fingerprint: string;
	siteIndex: number;
	fileName: string;
	contextLines: number;
	folderUri: string;
}

const CloneUriPayloadSchema = z.object({
	ctx: z.int().optional(),
	folder: z.string().min(1),
	fp: z.string().min(1),
});

function clampContextLines(lines: number): number {
	return Math.max(0, Math.min(50, Math.trunc(lines)));
}

/** Builds a `kiban-clone://` URI string keeping the source file extension. */
export function formatCloneUriString(ref: CloneDocumentRef): string {
	const safeName = encodeURIComponent(basename(ref.fileName));
	const payload = JSON.stringify({
		ctx: clampContextLines(ref.contextLines),
		folder: ref.folderUri,
		fp: ref.fingerprint,
	});
	return `${KIBAN_CLONE_SCHEME}://clone/${ref.siteIndex}/${safeName}?${encodeURIComponent(payload)}`;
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
	const segments = parsed.pathname.split('/').filter((seg) => seg.length > 0);
	const rawIndex = segments[0];
	const rawName = segments[1];
	if (rawIndex === undefined || rawName === undefined) {
		return null;
	}
	const siteIndex = Number.parseInt(rawIndex, 10);
	if (!Number.isInteger(siteIndex) || siteIndex < 0) {
		return null;
	}
	const rawQuery = parsed.search.startsWith('?') ? parsed.search.slice(1) : '';
	if (rawQuery.length === 0) {
		return null;
	}
	let decodedPayload: unknown;
	try {
		decodedPayload = JSON.parse(decodeURIComponent(rawQuery));
	} catch {
		return null;
	}
	const validated = CloneUriPayloadSchema.safeParse(decodedPayload);
	if (!validated.success) {
		return null;
	}
	const contextLines = clampContextLines(validated.data.ctx ?? 3);
	let fileName: string;
	try {
		fileName = decodeURIComponent(rawName);
	} catch {
		return null;
	}
	return {
		fingerprint: validated.data.fp,
		siteIndex,
		fileName,
		contextLines,
		folderUri: validated.data.folder,
	};
}
