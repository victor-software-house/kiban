import { describe, expect, it } from 'bun:test';
import {
	parseArchitectureOverview,
	parseClusterCompare,
	parseTrustStatus,
	parseWorkspaceDuplicates,
	parseWorkspaceStateChanged,
} from '@/protocol';

describe('protocol decoders', () => {
	it('parses workspaceDuplicates payloads matching kiban lsp wire schema', () => {
		const parsed = parseWorkspaceDuplicates({
			warmed: true,
			totalSites: 2,
			estimatedSavingsLines: 12,
			clusters: [
				{
					fingerprint: 'rust:deadbeef',
					tier: 2,
					similarityPercent: 92,
					maxTokens: 48,
					maxLines: 12,
					estimatedSavingsLines: 12,
					sites: [
						{
							path: 'src/a.rs',
							uri: 'file:///repo/src/a.rs',
							range: { start: { line: 1, character: 0 }, end: { line: 12, character: 1 } },
							line: 2,
							endLine: 13,
							tokens: 48,
							lines: 12,
							symbol: 'check_billing',
							preview: 'let trimmed = raw.trim();',
						},
						{
							path: 'src/b.rs',
							uri: 'file:///repo/src/b.rs',
							range: { start: { line: 1, character: 0 }, end: { line: 12, character: 1 } },
							line: 2,
							endLine: 13,
							tokens: 48,
							lines: 12,
							preview: 'let cleaned = raw.trim();',
						},
					],
				},
			],
		});
		expect(parsed.warmed).toBe(true);
		expect(parsed.clusters).toHaveLength(1);
		expect(parsed.clusters[0]?.sites[0]?.symbol).toBe('check_billing');
		expect(parsed.clusters[0]?.sites[1]?.symbol).toBeUndefined();
	});

	it('parses clusterCompare with holes, gaps, and null missing clusters', () => {
		expect(parseClusterCompare(null)).toBeNull();
		const parsed = parseClusterCompare({
			fingerprint: 'rust:1234',
			tier: 2,
			siteCount: 2,
			left: {
				siteIndex: 0,
				path: 'src/a.rs',
				uri: 'file:///repo/src/a.rs',
				languageId: 'rust',
				content: 'let a = "billing";',
				sliceStartLine: 1,
				cloneStartLine: 2,
				cloneEndLine: 5,
				cloneRangeInSlice: { start: { line: 1, character: 0 }, end: { line: 4, character: 1 } },
				realRange: { start: { line: 1, character: 0 }, end: { line: 4, character: 1 } },
			},
			right: {
				siteIndex: 1,
				path: 'src/b.rs',
				uri: 'file:///repo/src/b.rs',
				languageId: 'rust',
				content: 'let b = "auth";',
				sliceStartLine: 1,
				cloneStartLine: 2,
				cloneEndLine: 5,
				cloneRangeInSlice: { start: { line: 1, character: 0 }, end: { line: 4, character: 1 } },
				realRange: { start: { line: 1, character: 0 }, end: { line: 4, character: 1 } },
			},
			holes: [
				{
					paramName: 'p0',
					leftRange: { start: { line: 0, character: 8 }, end: { line: 0, character: 17 } },
					rightRange: { start: { line: 0, character: 8 }, end: { line: 0, character: 14 } },
					leftText: '"billing"',
					rightText: '"auth"',
				},
			],
			gaps: [{ side: 'right', line: 2, reason: 'inserted' }],
			extractApplicable: true,
			extractSummary: 'extractable with 1 parameter',
		});
		expect(parsed?.holes[0]?.paramName).toBe('p0');
		expect(parsed?.gaps[0]?.reason).toBe('inserted');
	});

	it('parses architectureOverview with flattened Diagnostic fields and DSM edges', () => {
		const parsed = parseArchitectureOverview({
			warmed: true,
			healthScore: 87.5,
			healthPillars: [
				{
					name: 'arch',
					raw_density: 0.1,
					shrunk_density: 0.08,
					score: 91.0,
					coverage_ratio: 1.0,
					weight: 1.0,
				},
			],
			layers: [
				{
					rule_id: 'arch/layer',
					severity: 'error',
					path: 'src/core/run.ts',
					span: { line: 1, column: 1, end_line: 1, end_column: 20, byte_start: 0, byte_end: 20 },
					message: 'layer contract forbids core importing ui',
					note: null,
					related: [],
					uri: 'file:///repo/src/core/run.ts',
					range: { start: { line: 0, character: 0 }, end: { line: 0, character: 19 } },
				},
			],
			cycles: [
				{
					members: ['src/ui/view.ts', 'src/core/run.ts'],
					memberUris: ['file:///repo/src/ui/view.ts', 'file:///repo/src/core/run.ts'],
					breakerEdges: [
						{
							fromPath: 'src/core/run.ts',
							fromUri: 'file:///repo/src/core/run.ts',
							toPath: 'src/ui/view.ts',
							toUri: 'file:///repo/src/ui/view.ts',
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
				cellEdges: [
					{
						row: 0,
						col: 1,
						fromGroup: 'src/core',
						toGroup: 'src/ui',
						isCycle: true,
						isViolation: true,
						edges: [
							{
								fromPath: 'src/core/run.ts',
								fromUri: 'file:///repo/src/core/run.ts',
								toPath: 'src/ui/view.ts',
								toUri: 'file:///repo/src/ui/view.ts',
								line: 1,
								rawSpecifier: '../ui/view',
								origin: 'direct',
							},
						],
					},
				],
				html: '<table></table>',
			},
			hotspots: [
				{
					path: 'src/util.ts',
					module: 'src/util',
					name: 'dedent',
					container: null,
					line: 4,
					signature: 'export function dedent(input: string): string',
					callers: 7,
				},
			],
			collisions: [],
		});
		expect(parsed.healthScore).toBe(87.5);
		expect(parsed.dsm.cellEdges[0]?.edges[0]?.origin).toBe('direct');
		expect(parsed.hotspots[0]?.name).toBe('dedent');
	});

	it('parses trustStatus and state change notifications and rejects invalid tiers', () => {
		const trust = parseTrustStatus({
			trusted: false,
			pendingCallbacks: ['custom/audit'],
			pendingDynamicGrammars: ['zig'],
			trustCommand: 'kiban trust',
		});
		expect(trust.trusted).toBe(false);
		expect(trust.pendingCallbacks).toEqual(['custom/audit']);

		const event = parseWorkspaceStateChanged({ kind: 'duplicates', revision: 4 });
		expect(event.revision).toBe(4);

		expect(() => parseWorkspaceStateChanged({ kind: 'unknown', revision: 1 })).toThrow();
	});
});
