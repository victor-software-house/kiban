import { describe, expect, it } from 'bun:test';
import {
	escapeHtml,
	findCellEdges,
	formatEdgeQuickPickLabel,
	parseDsmWebviewMessage,
	renderDsmWebviewHtml,
} from '@/dsmHtml';
import type { ArchitectureOverviewResponse } from '@/protocol';

const SAMPLE_OVERVIEW: ArchitectureOverviewResponse = {
	warmed: true,
	healthScore: 91.4,
	healthPillars: [],
	layers: [],
	cycles: [],
	drift: [],
	reachability: [],
	dsm: {
		labels: ['src/core', 'src/<script>ui</script>'],
		cycle_blocks: [0, 0],
		cells: [
			[0, 2],
			[1, 0],
		],
		total_edges: 3,
		cellEdges: [
			{
				row: 0,
				col: 1,
				fromGroup: 'src/core',
				toGroup: 'src/<script>ui</script>',
				isCycle: true,
				isViolation: true,
				edges: [
					{
						fromPath: 'src/core/run.ts',
						fromUri: 'file:///repo/src/core/run.ts',
						toPath: 'src/ui/view.ts',
						toUri: 'file:///repo/src/ui/view.ts',
						line: 14,
						rawSpecifier: '../ui/view',
						origin: 'direct',
					},
				],
			},
		],
		html: '<table></table>',
	},
	hotspots: [],
	collisions: [],
};

describe('DSM webview HTML generator and message boundary', () => {
	it('renders strict CSP with nonce and escapes untrusted group names and focus globs', () => {
		const html = renderDsmWebviewHtml(
			SAMPLE_OVERVIEW,
			{ dsmDepth: 2, focus: 'crates/"bad"', cyclesOnly: true },
			'abc123nonce',
		);
		expect(html).toContain(
			"default-src 'none'; style-src 'unsafe-inline'; script-src 'nonce-abc123nonce';",
		);
		expect(html).toContain('<script nonce="abc123nonce">');
		expect(html).not.toContain('<script>ui</script>');
		expect(html).toContain('src/&lt;script&gt;ui&lt;/script&gt;');
		expect(html).toContain('value="crates/&quot;bad&quot;"');
		expect(html).toContain('class="cell clickable violation"');
		expect(html).toContain('Health 91.4 / 100');
	});

	it('validates webview postMessage payloads strictly via Zod', () => {
		expect(
			parseDsmWebviewMessage({ type: 'query', dsmDepth: 3, focus: 'crates/*', cyclesOnly: false }),
		).toEqual({ type: 'query', dsmDepth: 3, focus: 'crates/*', cyclesOnly: false });
		expect(parseDsmWebviewMessage({ type: 'revealEdges', row: 0, col: 1 })).toEqual({
			type: 'revealEdges',
			row: 0,
			col: 1,
		});
		expect(parseDsmWebviewMessage({ type: 'exportHtml' })).toEqual({ type: 'exportHtml' });

		expect(() =>
			parseDsmWebviewMessage({ type: 'query', dsmDepth: 99, focus: '', cyclesOnly: false }),
		).toThrow();
		expect(() => parseDsmWebviewMessage({ type: 'exec', cmd: 'rm' })).toThrow();
	});

	it('looks up concrete cell edges and formats QuickPick labels cleanly', () => {
		const cell = findCellEdges(SAMPLE_OVERVIEW.dsm.cellEdges, 0, 1);
		expect(cell?.isViolation).toBe(true);
		const firstEdge = cell?.edges[0];
		expect(firstEdge).toBeDefined();
		if (firstEdge) {
			expect(formatEdgeQuickPickLabel(firstEdge)).toEqual({
				label: 'src/core/run.ts:14 -> src/ui/view.ts',
				description: '"../ui/view" (direct)',
			});
		}
		expect(escapeHtml(`a & "b" <c> 'd'`)).toBe('a &amp; &quot;b&quot; &lt;c&gt; &#39;d&#39;');
	});
});
