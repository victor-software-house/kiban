import * as z from 'zod';
import type { ArchitectureOverviewResponse, ConcreteImportEdge, DsmCellEdges } from '@/protocol';

export interface DsmQueryState {
	dsmDepth: number;
	focus: string;
	cyclesOnly: boolean;
}

export const DsmWebviewMessageSchema = z.discriminatedUnion('type', [
	z.object({
		type: z.literal('query'),
		dsmDepth: z.int().min(0).max(4),
		focus: z.string(),
		cyclesOnly: z.boolean(),
	}),
	z.object({
		type: z.literal('revealEdges'),
		row: z.int().nonnegative(),
		col: z.int().nonnegative(),
	}),
	z.object({
		type: z.literal('exportHtml'),
	}),
]);
export type DsmWebviewMessage = z.infer<typeof DsmWebviewMessageSchema>;

/** Parses a post message from the matrix view. */
export function parseDsmWebviewMessage(raw: unknown): DsmWebviewMessage {
	return DsmWebviewMessageSchema.parse(raw);
}

/** Escapes HTML chars for safe view text. */
export function escapeHtml(text: string): string {
	return text
		.replaceAll('&', '&amp;')
		.replaceAll('<', '&lt;')
		.replaceAll('>', '&gt;')
		.replaceAll('"', '&quot;')
		.replaceAll("'", '&#39;');
}

/** Formats one import edge for quick pick lists. */
export function formatEdgeQuickPickLabel(edge: ConcreteImportEdge): {
	label: string;
	description: string;
} {
	const lineNum = Math.max(1, edge.line);
	return {
		label: `${edge.fromPath}:${lineNum} -> ${edge.toPath}`,
		description: `"${edge.rawSpecifier}" (${edge.origin})`,
	};
}

/** Finds edges for cell `(row, col)`. */
export function findCellEdges(
	cellEdges: ReadonlyArray<DsmCellEdges>,
	row: number,
	col: number,
): DsmCellEdges | undefined {
	return cellEdges.find((cell) => cell.row === row && cell.col === col);
}

/** Builds the HTML page for the matrix panel. */
export function renderDsmWebviewHtml(
	overview: ArchitectureOverviewResponse,
	query: DsmQueryState,
	nonce: string,
): string {
	const { dsm } = overview;
	const cellMap = new Map<string, DsmCellEdges>();
	for (const cell of dsm.cellEdges) {
		cellMap.set(`${cell.row}:${cell.col}`, cell);
	}

	const headerCols = dsm.labels
		.map((label, idx) => `<th class="col-head" title="${escapeHtml(label)}">${idx + 1}</th>`)
		.join('');

	const bodyRows = dsm.labels
		.map((rowLabel, rowIdx) => {
			const rowCells = dsm.labels
				.map((colLabel, colIdx) => {
					if (rowIdx === colIdx) {
						return '<td class="cell diag">.</td>';
					}
					const count = dsm.cells[rowIdx]?.[colIdx] ?? 0;
					if (count === 0) {
						return '<td class="cell empty"></td>';
					}
					const meta = cellMap.get(`${rowIdx}:${colIdx}`);
					const isCycle = meta?.isCycle ?? false;
					const isViolation = meta?.isViolation ?? false;
					const classes = ['cell', 'clickable'];
					if (isViolation) {
						classes.push('violation');
					} else if (isCycle) {
						classes.push('cycle');
					} else {
						classes.push('dep');
					}
					return `<td class="${classes.join(' ')}" data-row="${rowIdx}" data-col="${colIdx}" data-from="${escapeHtml(rowLabel)}" data-to="${escapeHtml(colLabel)}" data-count="${count}" data-cycle="${isCycle ? '1' : '0'}" data-violation="${isViolation ? '1' : '0'}">${count}</td>`;
				})
				.join('');
			return `<tr><th class="row-head" title="${escapeHtml(rowLabel)}"><span class="idx">${rowIdx + 1}</span> ${escapeHtml(rowLabel)}</th>${rowCells}</tr>`;
		})
		.join('\n');

	const emptyBanner =
		dsm.labels.length === 0
			? '<p class="empty-msg">No module dependencies match the current filter.</p>'
			: `<div class="table-wrap"><table class="matrix"><thead><tr><th class="corner">Module</th>${headerCols}</tr></thead><tbody>${bodyRows}</tbody></table></div>`;

	const depthVal = Math.max(0, Math.min(4, Math.trunc(query.dsmDepth)));
	const checkedAttr = query.cyclesOnly ? ' checked' : '';
	const escapedFocus = escapeHtml(query.focus);
	const safeNonce = escapeHtml(nonce);

	return `<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; script-src 'nonce-${safeNonce}';">
<meta name="viewport" content="width=device-width, initial-scale=1.0">
<title>Kiban Architecture Matrix</title>
<style>
	:root {
		color-scheme: light dark;
	}
	body {
		margin: 0;
		padding: 16px;
		font-family: var(--vscode-font-family, system-ui, sans-serif);
		font-size: var(--vscode-font-size, 13px);
		color: var(--vscode-editor-foreground);
		background: var(--vscode-editor-background);
	}
	.toolbar {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 12px;
		padding: 10px 12px;
		margin-bottom: 12px;
		border: 1px solid var(--vscode-panel-border, rgba(128,128,128,0.35));
		border-radius: 6px;
		background: var(--vscode-sideBar-background, transparent);
	}
	.control {
		display: inline-flex;
		align-items: center;
		gap: 6px;
	}
	input[type="text"] {
		padding: 4px 8px;
		border-radius: 4px;
		border: 1px solid var(--vscode-input-border, rgba(128,128,128,0.4));
		background: var(--vscode-input-background);
		color: var(--vscode-input-foreground);
		min-width: 180px;
	}
	button {
		padding: 4px 10px;
		border: none;
		border-radius: 4px;
		cursor: pointer;
		background: var(--vscode-button-background);
		color: var(--vscode-button-foreground);
	}
	button:hover {
		background: var(--vscode-button-hoverBackground, var(--vscode-button-background));
	}
	button.secondary {
		background: var(--vscode-button-secondaryBackground, rgba(128,128,128,0.2));
		color: var(--vscode-button-secondaryForeground, var(--vscode-editor-foreground));
	}
	.summary {
		display: flex;
		flex-wrap: wrap;
		gap: 14px;
		align-items: center;
		margin-bottom: 12px;
		font-size: 12px;
	}
	.badge {
		padding: 2px 8px;
		border-radius: 999px;
		background: var(--vscode-badge-background);
		color: var(--vscode-badge-foreground);
		font-weight: 600;
	}
	.legend {
		display: inline-flex;
		gap: 10px;
		align-items: center;
	}
	.swatch {
		display: inline-block;
		width: 11px;
		height: 11px;
		border-radius: 2px;
		vertical-align: -1px;
		margin-right: 4px;
		border: 1px solid var(--vscode-panel-border, rgba(128,128,128,0.4));
	}
	.table-wrap {
		overflow: auto;
		max-height: calc(100vh - 150px);
	}
	table.matrix {
		border-collapse: collapse;
		font-family: var(--vscode-editor-font-family, monospace);
		font-size: 12px;
	}
	table.matrix th, table.matrix td {
		border: 1px solid var(--vscode-panel-border, rgba(128,128,128,0.3));
		padding: 4px 7px;
		text-align: center;
	}
	th.corner, th.row-head {
		text-align: left;
		white-space: nowrap;
		position: sticky;
		left: 0;
		background: var(--vscode-editor-background);
		z-index: 2;
	}
	th.col-head {
		position: sticky;
		top: 0;
		background: var(--vscode-editor-background);
		z-index: 1;
		min-width: 24px;
	}
	.idx {
		opacity: 0.6;
		margin-right: 4px;
	}
	td.diag, .swatch.diag {
		background: rgba(128, 128, 128, 0.14);
	}
	td.dep, .swatch.dep {
		background: rgba(56, 139, 253, 0.22);
	}
	td.cycle, .swatch.cycle {
		background: rgba(210, 153, 34, 0.30);
		font-weight: 700;
	}
	td.violation, .swatch.violation {
		background: rgba(248, 81, 73, 0.32);
		color: var(--vscode-errorForeground, inherit);
		font-weight: 700;
	}
	td.clickable {
		cursor: pointer;
	}
	td.clickable:hover {
		outline: 2px solid var(--vscode-focusBorder, #007fd4);
		outline-offset: -2px;
	}
	#tooltip {
		position: fixed;
		pointer-events: none;
		display: none;
		padding: 6px 10px;
		border-radius: 4px;
		background: var(--vscode-editorHoverWidget-background, #252526);
		color: var(--vscode-editorHoverWidget-foreground, #cccccc);
		border: 1px solid var(--vscode-editorHoverWidget-border, #454545);
		font-size: 12px;
		z-index: 100;
		max-width: 360px;
	}
	.empty-msg {
		opacity: 0.75;
		padding: 16px 0;
	}
</style>
</head>
<body>
<div class="toolbar">
	<label class="control">Depth: <input id="depth" type="range" min="0" max="4" value="${depthVal}"><strong id="depthValue">${depthVal}</strong></label>
	<label class="control">Focus: <input id="focus" type="text" value="${escapedFocus}" placeholder="e.g. crates/cli/**"></label>
	<label class="control"><input id="cyclesOnly" type="checkbox"${checkedAttr}> Cycles only</label>
	<button id="applyBtn" type="button">Apply</button>
	<button id="exportBtn" class="secondary" type="button">Export HTML</button>
</div>
<div class="summary">
	<span class="badge">Health ${overview.healthScore.toFixed(1)} / 100</span>
	<span>${dsm.labels.length} groups · ${dsm.total_edges} edges · ${overview.cycles.length} cycles · ${overview.layers.length} layer findings</span>
	<span class="legend">
		<span><i class="swatch diag"></i>self</span>
		<span><i class="swatch dep"></i>import</span>
		<span><i class="swatch cycle"></i>cycle</span>
		<span><i class="swatch violation"></i>violation</span>
	</span>
</div>
${emptyBanner}
<div id="tooltip"></div>
<script nonce="${safeNonce}">
(() => {
	const vscode = acquireVsCodeApi();
	const depthEl = document.getElementById('depth');
	const depthValEl = document.getElementById('depthValue');
	const focusEl = document.getElementById('focus');
	const cyclesEl = document.getElementById('cyclesOnly');
	const applyBtn = document.getElementById('applyBtn');
	const exportBtn = document.getElementById('exportBtn');
	const tooltip = document.getElementById('tooltip');

	function sendQuery() {
		vscode.postMessage({
			type: 'query',
			dsmDepth: Number.parseInt(depthEl.value, 10),
			focus: focusEl.value.trim(),
			cyclesOnly: Boolean(cyclesEl.checked),
		});
	}

	depthEl.addEventListener('input', () => {
		depthValEl.textContent = depthEl.value;
	});
	depthEl.addEventListener('change', sendQuery);
	cyclesEl.addEventListener('change', sendQuery);
	applyBtn.addEventListener('click', sendQuery);
	focusEl.addEventListener('keydown', (ev) => {
		if (ev.key === 'Enter') {
			sendQuery();
		}
	});
	exportBtn.addEventListener('click', () => {
		vscode.postMessage({ type: 'exportHtml' });
	});

	for (const cell of document.querySelectorAll('td.clickable')) {
		cell.addEventListener('click', () => {
			vscode.postMessage({
				type: 'revealEdges',
				row: Number.parseInt(cell.dataset.row || '0', 10),
				col: Number.parseInt(cell.dataset.col || '0', 10),
			});
		});
		cell.addEventListener('mouseenter', (ev) => {
			const flags = [];
			if (cell.dataset.violation === '1') flags.push('boundary violation');
			if (cell.dataset.cycle === '1') flags.push('cycle');
			const tag = flags.length > 0 ? ' [' + flags.join(', ') + ']' : '';
			tooltip.textContent = cell.dataset.from + ' -> ' + cell.dataset.to + ' (' + cell.dataset.count + ' imports)' + tag + ' - click to jump';
			tooltip.style.display = 'block';
			tooltip.style.left = (ev.clientX + 12) + 'px';
			tooltip.style.top = (ev.clientY + 12) + 'px';
		});
		cell.addEventListener('mousemove', (ev) => {
			tooltip.style.left = (ev.clientX + 12) + 'px';
			tooltip.style.top = (ev.clientY + 12) + 'px';
		});
		cell.addEventListener('mouseleave', () => {
			tooltip.style.display = 'none';
		});
	}
})();
</script>
</body>
</html>`;
}
