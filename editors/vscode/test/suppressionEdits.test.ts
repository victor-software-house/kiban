import { describe, expect, it } from 'bun:test';
import {
	appendKibanIgnorePaths,
	extractIgnorePathsForNode,
	formatIgnorePattern,
	normalizeIgnorePath,
	parseDuplicateNodeArg,
	upsertDuplicateBaselineToml,
} from '@/suppressionEdits';

const SAMPLE_CLUSTER = {
	fingerprint: 'rust:0123456789abcdef',
	tier: 2,
	similarityPercent: 95,
	maxTokens: 48,
	maxLines: 12,
	estimatedSavingsLines: 12,
	sites: [
		{
			path: 'src/billing.rs',
			uri: 'file:///acme/src/billing.rs',
			range: { start: { line: 4, character: 0 }, end: { line: 15, character: 1 } },
			line: 5,
			endLine: 16,
			tokens: 48,
			lines: 12,
			symbol: 'calc_total',
			preview: 'let amount = raw.trim();',
		},
		{
			path: 'src/orders.rs',
			uri: 'file:///acme/src/orders.rs',
			range: { start: { line: 9, character: 0 }, end: { line: 20, character: 1 } },
			line: 10,
			endLine: 21,
			tokens: 48,
			lines: 12,
			symbol: 'calc_subtotal',
			preview: 'let total = raw.trim();',
		},
		{
			path: 'src/billing.rs',
			uri: 'file:///acme/src/billing.rs',
			range: { start: { line: 30, character: 0 }, end: { line: 41, character: 1 } },
			line: 31,
			endLine: 42,
			tokens: 48,
			lines: 12,
			preview: 'let amount = raw.trim();',
		},
	],
};

describe('baseline.toml and .kibanignore edit helpers', () => {
	it('creates a new [duplicates] table when baseline.toml is empty', () => {
		const res = upsertDuplicateBaselineToml('', 'rust:0123456789abcdef', 3);
		expect(res.changed).toBe(true);
		expect(res.content).toBe('[duplicates]\n"rust:0123456789abcdef" = 3\n');
	});

	it('preserves existing sections and comments when adding [duplicates]', () => {
		const existing = ['# Temporary caps', '[files]', '"src/legacy.rs" = 610', ''].join('\n');
		const res = upsertDuplicateBaselineToml(existing, 'ts:deadbeef', 2);
		expect(res.changed).toBe(true);
		expect(res.content).toBe(
			[
				'# Temporary caps',
				'[files]',
				'"src/legacy.rs" = 610',
				'',
				'[duplicates]',
				'"ts:deadbeef" = 2',
				'',
			].join('\n'),
		);
	});

	it('inserts into existing [duplicates] before the next table and updates caps idempotently', () => {
		const existing = [
			'[duplicates]',
			'"rust:1111" = 2',
			'',
			'[diagnostics]',
			'"src/lib.rs::arch/layer" = 1',
			'',
		].join('\n');

		const added = upsertDuplicateBaselineToml(existing, 'rust:2222', 4);
		expect(added.changed).toBe(true);
		expect(added.content).toBe(
			[
				'[duplicates]',
				'"rust:1111" = 2',
				'"rust:2222" = 4',
				'',
				'[diagnostics]',
				'"src/lib.rs::arch/layer" = 1',
				'',
			].join('\n'),
		);

		const same = upsertDuplicateBaselineToml(added.content, 'rust:2222', 4);
		expect(same.changed).toBe(false);

		const tightened = upsertDuplicateBaselineToml(added.content, 'rust:2222', 3);
		expect(tightened.changed).toBe(true);
		expect(tightened.content).toContain('"rust:2222" = 3\n');
		expect(tightened.content).not.toContain('"rust:2222" = 4');
	});

	it('rejects invalid baseline inputs via Zod', () => {
		expect(() => upsertDuplicateBaselineToml('', '', 2)).toThrow();
		expect(() => upsertDuplicateBaselineToml('', 'rust:abc', 1)).toThrow();
	});

	it('writes .kibanignore rules with # reason: metadata and skips existing patterns', () => {
		const created = appendKibanIgnorePaths(
			'',
			['./src/billing.rs', String.raw`src\orders.rs`, 'src/billing.rs'],
			'Accepted duplicate\nin sample module',
		);
		expect(created.addedPaths).toEqual(['src/billing.rs', 'src/orders.rs']);
		expect(created.content).toBe(
			'# reason: Accepted duplicate in sample module\nsrc/billing.rs\nsrc/orders.rs\n',
		);

		const existing = ['# reason: Generated fixtures', '/src/billing.rs', '!src/orders.rs', ''].join(
			'\n',
		);
		const appended = appendKibanIgnorePaths(
			existing,
			['src/billing.rs', 'src/orders.rs'],
			'Accepted clone',
		);
		expect(appended.addedPaths).toEqual(['src/orders.rs']);
		expect(appended.content).toBe(
			[
				'# reason: Generated fixtures',
				'/src/billing.rs',
				'!src/orders.rs',
				'',
				'# reason: Accepted clone',
				'src/orders.rs',
				'',
			].join('\n'),
		);

		const noOp = appendKibanIgnorePaths(appended.content, ['src/orders.rs'], 'Duplicate entry');
		expect(noOp.addedPaths).toEqual([]);
		expect(noOp.content).toBe(appended.content);
	});

	it('anchors root-level files and escapes glob metacharacters in .kibanignore patterns', () => {
		expect(formatIgnorePattern('build.rs')).toBe('/build.rs');
		expect(formatIgnorePattern('/build.rs')).toBe('/build.rs');
		expect(formatIgnorePattern('app/[id]/page.tsx')).toBe('app/[[]id[]]/page.tsx');
		expect(formatIgnorePattern('[slug]*?{a}.tsx')).toBe('/[[]slug[]][*][?][{]a[}].tsx');
		expect(formatIgnorePattern('#gen/foo.rs')).toBe('/#gen/foo.rs');
		expect(formatIgnorePattern('!gen/bar.rs')).toBe('/!gen/bar.rs');

		const existing = [
			'# reason: Unanchored name elsewhere',
			'build.rs',
			'app/[id]/page.tsx',
			'',
		].join('\n');
		const added = appendKibanIgnorePaths(
			existing,
			['build.rs', 'app/[id]/page.tsx'],
			'Root build script and dynamic route',
		);
		expect(added.addedPaths).toEqual(['/build.rs', 'app/[[]id[]]/page.tsx']);
		expect(added.content).toBe(
			[
				'# reason: Unanchored name elsewhere',
				'build.rs',
				'app/[id]/page.tsx',
				'',
				'# reason: Root build script and dynamic route',
				'/build.rs',
				'app/[[]id[]]/page.tsx',
				'',
			].join('\n'),
		);

		const deduped = appendKibanIgnorePaths(
			added.content,
			['./build.rs', 'app/[id]/page.tsx'],
			'Already anchored and escaped',
		);
		expect(deduped.addedPaths).toEqual([]);
		expect(deduped.content).toBe(added.content);
	});

	it('validates duplicate node args with Zod and deduplicates ignore paths', () => {
		expect(normalizeIgnorePath(String.raw`./src\foo/bar.ts`)).toBe('src/foo/bar.ts');
		expect(parseDuplicateNodeArg({ tag: 'unknown' })).toBeNull();
		expect(parseDuplicateNodeArg(null)).toBeNull();

		const clusterNode = parseDuplicateNodeArg({
			tag: 'cluster',
			folderUri: 'file:///acme',
			cluster: SAMPLE_CLUSTER,
		});
		expect(clusterNode).not.toBeNull();
		if (clusterNode !== null) {
			expect(extractIgnorePathsForNode(clusterNode)).toEqual(['src/billing.rs', 'src/orders.rs']);
		}

		const firstSite = SAMPLE_CLUSTER.sites[0];
		const siteNode = parseDuplicateNodeArg({
			tag: 'site',
			folderUri: 'file:///acme',
			cluster: SAMPLE_CLUSTER,
			site: firstSite,
			siteIndex: 0,
		});
		expect(siteNode).not.toBeNull();
		if (siteNode !== null) {
			expect(extractIgnorePathsForNode(siteNode)).toEqual(['src/billing.rs']);
		}
	});
});
