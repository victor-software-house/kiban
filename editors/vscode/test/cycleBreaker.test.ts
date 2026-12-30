import { describe, expect, it } from 'bun:test';
import {
	formatCycleBreakerDescription,
	parseCycleBreakerCommandArg,
	resolveCycleBreakerTarget,
} from '@/cycleBreaker';
import type { ArchitectureOverviewResponse, CycleEdge, DsmCellEdges } from '@/protocol';
import { buildArchChildNodes, buildArchRootNodes } from '@/views/treeModels';

const BREAKER_EDGE: CycleEdge = {
	fromPath: 'src/core/service.ts',
	fromUri: 'file:///acme/src/core/service.ts',
	toPath: 'src/ui/panel.ts',
	toUri: 'file:///acme/src/ui/panel.ts',
};

const CELL_EDGES: ReadonlyArray<DsmCellEdges> = [
	{
		row: 0,
		col: 1,
		fromGroup: 'src/core',
		toGroup: 'src/ui',
		isCycle: true,
		isViolation: true,
		edges: [
			{
				fromPath: 'src/core/service.ts',
				fromUri: 'file:///acme/src/core/service.ts',
				toPath: 'src/ui/panel.ts',
				toUri: 'file:///acme/src/ui/panel.ts',
				line: 4,
				rawSpecifier: '@/ui',
				origin: 'barrel',
			},
			{
				fromPath: 'src/core/service.ts',
				fromUri: 'file:///acme/src/core/service.ts',
				toPath: 'src/ui/panel.ts',
				toUri: 'file:///acme/src/ui/panel.ts',
				line: 19,
				rawSpecifier: '@/ui/panel',
				origin: 'direct',
			},
			{
				fromPath: 'src/core/service.ts',
				fromUri: 'file:///acme/src/core/service.ts',
				toPath: 'src/ui/panel.ts',
				toUri: 'file:///acme/src/ui/panel.ts',
				line: 12,
				rawSpecifier: '@/ui/panel',
				origin: 'direct',
			},
		],
	},
];

describe('cycle-breaker target resolution and validation', () => {
	it('prefers direct edges and lowest line number when resolving concrete imports', () => {
		const resolved = resolveCycleBreakerTarget('file:///acme', BREAKER_EDGE, CELL_EDGES);
		expect(resolved).toEqual({
			folderUri: 'file:///acme',
			fromPath: 'src/core/service.ts',
			fromUri: 'file:///acme/src/core/service.ts',
			fromLine: 12,
			toPath: 'src/ui/panel.ts',
			toUri: 'file:///acme/src/ui/panel.ts',
			rawSpecifier: '@/ui/panel',
			origin: 'direct',
		});
		expect(formatCycleBreakerDescription(resolved)).toBe('line 12 · "@/ui/panel"');
	});

	it('falls back cleanly when no concrete DSM edge matches', () => {
		const resolved = resolveCycleBreakerTarget('file:///acme', BREAKER_EDGE, []);
		expect(resolved.fromLine).toBeNull();
		expect(resolved.rawSpecifier).toBeNull();
		expect(resolved.origin).toBeNull();
		expect(formatCycleBreakerDescription(resolved)).toBeUndefined();
	});

	it('validates tree node, direct target, and raw edge arguments via Zod', () => {
		const resolved = resolveCycleBreakerTarget('file:///acme', BREAKER_EDGE, CELL_EDGES);
		const fromNode = parseCycleBreakerCommandArg({
			tag: 'cycleBreaker',
			folderUri: 'file:///acme',
			edge: BREAKER_EDGE,
			target: resolved,
		});
		expect(fromNode).toEqual(resolved);

		const fromTarget = parseCycleBreakerCommandArg(resolved);
		expect(fromTarget).toEqual(resolved);

		const fromEdge = parseCycleBreakerCommandArg({
			folderUri: 'file:///acme',
			edge: BREAKER_EDGE,
		});
		expect(fromEdge?.fromUri).toBe(BREAKER_EDGE.fromUri);
		expect(fromEdge?.toUri).toBe(BREAKER_EDGE.toUri);
		expect(fromEdge?.fromLine).toBeNull();

		expect(parseCycleBreakerCommandArg(null)).toBeNull();
		expect(parseCycleBreakerCommandArg({ tag: 'cycleMember', path: 'a.ts' })).toBeNull();
	});

	it('populates resolved cycleBreaker targets inside Architecture tree nodes', () => {
		const overview: ArchitectureOverviewResponse = {
			warmed: true,
			healthScore: 81.0,
			healthPillars: [],
			layers: [],
			cycles: [
				{
					members: ['src/core/service.ts', 'src/ui/panel.ts'],
					memberUris: ['file:///acme/src/core/service.ts', 'file:///acme/src/ui/panel.ts'],
					breakerEdges: [BREAKER_EDGE],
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
				cellEdges: [...CELL_EDGES],
				html: '<table></table>',
			},
			hotspots: [],
			collisions: [],
		};

		const roots = buildArchRootNodes([{ folderUri: 'file:///acme', folderName: 'acme', overview }]);
		const cyclesSection = roots[2];
		expect(cyclesSection?.tag).toBe('section');
		if (cyclesSection?.tag === 'section') {
			const cycleNodes = buildArchChildNodes(cyclesSection);
			const cycleNode = cycleNodes[0];
			expect(cycleNode?.tag).toBe('cycle');
			if (cycleNode?.tag === 'cycle') {
				const children = buildArchChildNodes(cycleNode);
				const breakerNode = children.find((item) => item.tag === 'cycleBreaker');
				expect(breakerNode?.tag).toBe('cycleBreaker');
				if (breakerNode?.tag === 'cycleBreaker') {
					expect(breakerNode.target.fromLine).toBe(12);
					expect(breakerNode.target.rawSpecifier).toBe('@/ui/panel');
				}
			}
		}
	});
});
