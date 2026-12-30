import * as z from 'zod';
import { CloneClusterViewSchema, CloneSiteViewSchema } from '@/protocol';

export const BaselineClusterInputSchema = z.object({
	fingerprint: z.string().trim().min(1),
	siteCount: z.int().min(2),
});
export type BaselineClusterInput = z.infer<typeof BaselineClusterInputSchema>;

export const IgnorePathsInputSchema = z.object({
	paths: z.array(z.string().trim().min(1)).min(1),
	reason: z.string().trim().min(1),
});
export type IgnorePathsInput = z.infer<typeof IgnorePathsInputSchema>;

export const DuplicateNodeArgSchema = z.discriminatedUnion('tag', [
	z.object({
		tag: z.literal('cluster'),
		folderUri: z.string().min(1),
		cluster: CloneClusterViewSchema,
	}),
	z.object({
		tag: z.literal('site'),
		folderUri: z.string().min(1),
		cluster: CloneClusterViewSchema,
		site: CloneSiteViewSchema,
		siteIndex: z.int().nonnegative(),
	}),
]);
export type DuplicateNodeArg = z.infer<typeof DuplicateNodeArgSchema>;

export interface BaselineEditResult {
	content: string;
	changed: boolean;
}

export interface IgnoreEditResult {
	content: string;
	addedPaths: Array<string>;
}

/** Checks a command input for a clone group or site node. */
export function parseDuplicateNodeArg(raw: unknown): DuplicateNodeArg | null {
	const parsed = DuplicateNodeArgSchema.safeParse(raw);
	return parsed.success ? parsed.data : null;
}

function escapeTomlBasicString(value: string): string {
	let out = '';
	for (const ch of value) {
		switch (ch) {
			case '\\':
				out += String.raw`\\`;
				break;
			case '"':
				out += String.raw`\"`;
				break;
			case '\b':
				out += String.raw`\b`;
				break;
			case '\t':
				out += String.raw`\t`;
				break;
			case '\n':
				out += String.raw`\n`;
				break;
			case '\f':
				out += String.raw`\f`;
				break;
			case '\r':
				out += String.raw`\r`;
				break;
			default:
				out += ch;
				break;
		}
	}
	return `"${out}"`;
}

function stripTomlComment(line: string): string {
	let inDouble = false;
	let inSingle = false;
	let escaped = false;
	for (let i = 0; i < line.length; i += 1) {
		const ch = line[i];
		if (inDouble) {
			if (escaped) {
				escaped = false;
			} else if (ch === '\\') {
				escaped = true;
			} else if (ch === '"') {
				inDouble = false;
			}
		} else if (inSingle) {
			if (ch === "'") {
				inSingle = false;
			}
		} else if (ch === '"') {
			inDouble = true;
		} else if (ch === "'") {
			inSingle = true;
		} else if (ch === '#') {
			return line.slice(0, i);
		}
	}
	return line;
}

function parseTomlSectionHeader(line: string): string | null {
	const cleaned = stripTomlComment(line).trim();
	if (!cleaned.startsWith('[') || !cleaned.endsWith(']') || cleaned.startsWith('[[')) {
		return null;
	}
	const inner = cleaned.slice(1, -1).trim();
	return inner.length > 0 ? inner : null;
}

function parseTomlKeyValue(line: string): { key: string; rawValue: string } | null {
	const cleaned = stripTomlComment(line).trim();
	if (cleaned.length === 0 || cleaned.startsWith('[')) {
		return null;
	}
	if (cleaned.startsWith('"')) {
		let key = '';
		let i = 1;
		while (i < cleaned.length) {
			const ch = cleaned[i];
			if (ch === '\\') {
				const next = cleaned[i + 1];
				if (next === undefined) {
					return null;
				}
				switch (next) {
					case '\\':
						key += '\\';
						break;
					case '"':
						key += '"';
						break;
					case 'n':
						key += '\n';
						break;
					case 'r':
						key += '\r';
						break;
					case 't':
						key += '\t';
						break;
					default:
						key += next;
						break;
				}
				i += 2;
				continue;
			}
			if (ch === '"') {
				const rest = cleaned.slice(i + 1).trim();
				if (!rest.startsWith('=')) {
					return null;
				}
				return { key, rawValue: rest.slice(1).trim() };
			}
			key += ch;
			i += 1;
		}
		return null;
	}
	if (cleaned.startsWith("'")) {
		const endQuote = cleaned.indexOf("'", 1);
		if (endQuote === -1) {
			return null;
		}
		const key = cleaned.slice(1, endQuote);
		const rest = cleaned.slice(endQuote + 1).trim();
		if (!rest.startsWith('=')) {
			return null;
		}
		return { key, rawValue: rest.slice(1).trim() };
	}
	const eqIdx = cleaned.indexOf('=');
	if (eqIdx === -1) {
		return null;
	}
	const key = cleaned.slice(0, eqIdx).trim();
	if (key.length === 0) {
		return null;
	}
	return { key, rawValue: cleaned.slice(eqIdx + 1).trim() };
}

/** Adds or updates a clone cap in `.kiban/baseline.toml`. */
export function upsertDuplicateBaselineToml(
	existingText: string,
	fingerprint: string,
	siteCount: number,
): BaselineEditResult {
	const validated = BaselineClusterInputSchema.parse({ fingerprint, siteCount });
	const entryLine = `${escapeTomlBasicString(validated.fingerprint)} = ${validated.siteCount}`;

	const normalized = existingText.replaceAll('\r\n', '\n');
	if (normalized.trim().length === 0) {
		return {
			content: `[duplicates]\n${entryLine}\n`,
			changed: true,
		};
	}

	const lines = normalized.endsWith('\n')
		? normalized.slice(0, -1).split('\n')
		: normalized.split('\n');

	let dupSectionStart = -1;
	let dupSectionEnd = lines.length;
	for (let i = 0; i < lines.length; i += 1) {
		const header = parseTomlSectionHeader(lines[i] ?? '');
		if (header === null) {
			continue;
		}
		if (header === 'duplicates') {
			dupSectionStart = i;
			dupSectionEnd = lines.length;
			for (let j = i + 1; j < lines.length; j += 1) {
				if (parseTomlSectionHeader(lines[j] ?? '') !== null) {
					dupSectionEnd = j;
					break;
				}
			}
			break;
		}
	}

	if (dupSectionStart === -1) {
		const trimmedEnd = [...lines];
		while (trimmedEnd.length > 0 && (trimmedEnd.at(-1) ?? '').trim().length === 0) {
			trimmedEnd.pop();
		}
		trimmedEnd.push('', '[duplicates]', entryLine);
		return {
			content: `${trimmedEnd.join('\n')}\n`,
			changed: true,
		};
	}

	for (let i = dupSectionStart + 1; i < dupSectionEnd; i += 1) {
		const kv = parseTomlKeyValue(lines[i] ?? '');
		if (kv && kv.key === validated.fingerprint) {
			const existingCap = Number.parseInt(kv.rawValue, 10);
			if (Number.isInteger(existingCap) && existingCap === validated.siteCount) {
				return {
					content: `${lines.join('\n')}\n`,
					changed: false,
				};
			}
			const updated = [...lines];
			updated[i] = entryLine;
			return {
				content: `${updated.join('\n')}\n`,
				changed: true,
			};
		}
	}

	let insertAt = dupSectionEnd;
	while (insertAt > dupSectionStart + 1 && (lines[insertAt - 1] ?? '').trim().length === 0) {
		insertAt -= 1;
	}
	const inserted = [...lines.slice(0, insertAt), entryLine, ...lines.slice(insertAt)];
	return {
		content: `${inserted.join('\n')}\n`,
		changed: true,
	};
}

const GLOB_META_RE = /[*?[\]{}]/g;

/** Cleans a folder path for `.kibanignore`. */
export function normalizeIgnorePath(rawPath: string): string {
	let cleaned = rawPath.trim().replaceAll('\\', '/');
	while (cleaned.startsWith('./')) {
		cleaned = cleaned.slice(2);
	}
	while (cleaned.startsWith('/')) {
		cleaned = cleaned.slice(1);
	}
	return cleaned;
}

/** Escapes glob metacharacters and anchors root-level paths for `.kibanignore`. */
export function formatIgnorePattern(rawPath: string): string {
	const cleaned = normalizeIgnorePath(rawPath);
	if (cleaned.length === 0) {
		return '';
	}
	const escaped = cleaned.replaceAll(GLOB_META_RE, (ch) => `[${ch}]`);
	const needsAnchor = !escaped.includes('/') || escaped.startsWith('#') || escaped.startsWith('!');
	return needsAnchor ? `/${escaped}` : escaped;
}

function canonicalizeExistingIgnorePattern(rawLine: string): string {
	let cleaned = rawLine.trim().replaceAll('\\', '/');
	while (cleaned.startsWith('./')) {
		cleaned = cleaned.slice(2);
	}
	if (cleaned.startsWith('/')) {
		const rest = cleaned.replace(/^\/+/, '');
		if (rest.length === 0) {
			return '';
		}
		const keepAnchor = !rest.includes('/') || rest.startsWith('#') || rest.startsWith('!');
		return keepAnchor ? `/${rest}` : rest;
	}
	return cleaned;
}

function collectExistingIgnorePatterns(content: string): Set<string> {
	const existing = new Set<string>();
	for (const rawLine of content.replaceAll('\r\n', '\n').split('\n')) {
		const trimmed = rawLine.trim();
		if (trimmed.length === 0 || trimmed.startsWith('#') || trimmed.startsWith('!')) {
			continue;
		}
		const pattern = canonicalizeExistingIgnorePattern(trimmed);
		if (pattern.length > 0) {
			existing.add(pattern);
		}
	}
	return existing;
}

/** Adds paths with a `# reason:` line to `.kibanignore`. */
export function appendKibanIgnorePaths(
	existingText: string,
	paths: ReadonlyArray<string>,
	reason: string,
): IgnoreEditResult {
	const validated = IgnorePathsInputSchema.parse({ paths, reason });
	const normalizedReason = validated.reason.replaceAll(/[\r\n]+/g, ' ').trim();
	const existingPatterns = collectExistingIgnorePatterns(existingText);
	const addedPaths: Array<string> = [];

	for (const candidate of validated.paths) {
		const pattern = formatIgnorePattern(candidate);
		if (pattern.length === 0 || existingPatterns.has(pattern)) {
			continue;
		}
		existingPatterns.add(pattern);
		addedPaths.push(pattern);
	}

	if (addedPaths.length === 0) {
		return {
			content: existingText,
			addedPaths: [],
		};
	}

	const block = `# reason: ${normalizedReason}\n${addedPaths.join('\n')}\n`;
	const normalizedExisting = existingText.replaceAll('\r\n', '\n');
	if (normalizedExisting.trim().length === 0) {
		return {
			content: block,
			addedPaths,
		};
	}
	const trimmed = normalizedExisting.replace(/\n+$/u, '');
	return {
		content: `${trimmed}\n\n${block}`,
		addedPaths,
	};
}

/** Lists unique paths to ignore for a clone node. */
export function extractIgnorePathsForNode(node: DuplicateNodeArg): Array<string> {
	switch (node.tag) {
		case 'site':
			return [normalizeIgnorePath(node.site.path)];
		case 'cluster': {
			const seen = new Set<string>();
			const out: Array<string> = [];
			for (const site of node.cluster.sites) {
				const norm = normalizeIgnorePath(site.path);
				if (norm.length > 0 && !seen.has(norm)) {
					seen.add(norm);
					out.push(norm);
				}
			}
			return out;
		}
	}
}
