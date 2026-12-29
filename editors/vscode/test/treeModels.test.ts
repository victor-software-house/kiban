import { describe, expect, it } from 'bun:test';
import { buildCodeLensSpecsForDocument } from '@/codeLensSpecs';
import type { ArchitectureOverviewResponse, CloneClusterView } from '@/protocol';
import {
	buildArchChildNodes,
	buildArchRootNodes,
	buildDuplicateChildNodes,
	buildDuplicateRootNodes,
	buildHotspotChildNodes,
	buildHotspotRootNodes,
	buildStatusBarPresentation,
	formatClusterLabel,
} from '@/views/treeModels';

const SAMPLE_CLUSTER: CloneClusterView = {
	fingerprint: 'rust:abc123',
	tier: 2,
	similarityPercent: 94,
	maxTokens: 42,
	maxLines: 10,
	estimatedSavingsLines: 10,
	sites: [
		{
			path: 'src/billing.rs',
			uri: 'file:///repo/src/billing.rs',
			range: { start: { line: 4, character: 0 }, end: { line: 13, character: 1 } },
			line: 5,
			endLine: 14,
			tokens: 42,
			lines: 10,
			symbol: 'check_billing',
			preview: 'let trimmed = raw.trim();',
		},
		{
			path: 'src/auth.rs',
			uri: 'file:///repo/src/auth.rs',
			range: { start: { line: 8, character: 0 }, end: { line: 17, character: 1 } },
			line: 9,
			endLine: 18,
			tokens: 42,
			lines: 10,
			symbol: 'check_auth',
			preview: 'let cleaned = raw.trim();',
		},
	],
};

const SAMPLE_OVERVIEW: ArchitectureOverviewResponse = {
	warmed: true,
	healthScore: 84.2,
	healthPillars: [
		{
			name: 'arch',
			raw_density: 0.2,
			shrunk_density: 0.15,
			score: 84.2,
			coverage_ratio: 1,
			weight: 1,
		},
	],
	layers: [],
	cycles: [
		{
			members: ['src/ui/a.ts', 'src/core/b.ts'],
			memberUris: ['file:///repo/src/ui/a.ts', 'file:///repo/src/core/b.ts'],
			breakerEdges: [
				{
					fromPath: 'src/core/b.ts',
					fromUri: 'file:///repo/src/core/b.ts',
					toPath: 'src/ui/a.ts',
					toUri: 'file:///repo/src/ui/a.ts',
				},
			],
		},
	],
	drift: [],
	reachability: [],
	dsm: {
		labels: ['src/core', 'src/ui'],
		cycle_blocks: [0, 0],
		cells: [
			[0, 1],
			[1, 0],
		],
		total_edges: 2,
		cellEdges: [],
		html: '<table></table>',
	},
	hotspots: [
		{
			path: 'src/util.ts',
			module: 'src/util',
			name: 'dedent',
			container: null,
			line: 12,
			signature: 'export function dedent(s: string): string',
			callers: 9,
		},
	],
	collisions: [],
};

describe('tree models, CodeLens specs, and status bar presentation', () => {
	it('builds duplicate cluster and site hierarchy and CodeLens entries', () => {
		const roots = buildDuplicateRootNodes([
			{
				folderUri: 'file:///repo',
				folderName: 'repo',
				data: {
					warmed: true,
					clusters: [SAMPLE_CLUSTER],
					totalSites: 2,
					estimatedSavingsLines: 10,
				},
			},
		]);
		expect(roots).toHaveLength(1);
		const first = roots[0];
		expect(first?.tag).toBe('cluster');
		if (first?.tag === 'cluster') {
			expect(formatClusterLabel(first.cluster)).toBe('T2 · 94% · check_billing');
			const sites = buildDuplicateChildNodes(first);
			expect(sites).toHaveLength(2);
		}

		const lenses = buildCodeLensSpecsForDocument('file:///repo/src/billing.rs', [SAMPLE_CLUSTER]);
		expect(lenses.map((l) => l.title)).toEqual([
			'Kiban: Duplicate (T2 · 94% · 2 sites)',
			'Compare with auth.rs:9',
			'Extract helper',
		]);
	});

	it('builds architecture sections with cycle members and breaker edges', () => {
		const roots = buildArchRootNodes([
			{ folderUri: 'file:///repo', folderName: 'repo', overview: SAMPLE_OVERVIEW },
		]);
		expect(roots.map((node) => node.tag)).toEqual([
			'health',
			'section',
			'section',
			'section',
			'section',
		]);
		const cyclesSection = roots[2];
		expect(cyclesSection?.tag).toBe('section');
		if (cyclesSection?.tag === 'section') {
			const cycles = buildArchChildNodes(cyclesSection);
			expect(cycles).toHaveLength(1);
			const cycleNode = cycles[0];
			if (cycleNode) {
				const membersAndBreakers = buildArchChildNodes(cycleNode);
				expect(membersAndBreakers.map((c) => c.tag)).toEqual([
					'cycleMember',
					'cycleMember',
					'cycleBreaker',
				]);
			}
		}
	});

	it('builds hotspot and collision sections and status bar trust warnings', () => {
		const roots = buildHotspotRootNodes([
			{ folderUri: 'file:///repo', folderName: 'repo', overview: SAMPLE_OVERVIEW },
		]);
		expect(roots).toHaveLength(2);
		const hotspotSection = roots[0];
		if (hotspotSection) {
			const entries = buildHotspotChildNodes(hotspotSection);
			expect(entries).toHaveLength(1);
			expect(entries[0]?.tag).toBe('hotspot');
		}

		const untrusted = buildStatusBarPresentation(
			SAMPLE_OVERVIEW,
			{
				trusted: false,
				pendingCallbacks: ['custom/audit'],
				pendingDynamicGrammars: [],
				trustCommand: 'kiban trust',
			},
			1,
		);
		expect(untrusted.tone).toBe('warning');
		expect(untrusted.text).toContain('untrusted');
		expect(untrusted.tooltip).toContain('kiban trust');

		const clean = buildStatusBarPresentation(
			{ ...SAMPLE_OVERVIEW, cycles: [] },
			{
				trusted: true,
				pendingCallbacks: [],
				pendingDynamicGrammars: [],
				trustCommand: 'kiban trust',
			},
			0,
		);
		expect(clean.tone).toBe('normal');
		expect(clean.text).toBe('$(layers) kiban 84');
	});
});
