import { randomBytes } from 'node:crypto';
import * as vscode from 'vscode';
import type { WorkspaceClientManager } from '@/client';
import { openSourceLocation } from '@/diffViewer';
import {
	findCellEdges,
	formatEdgeQuickPickLabel,
	parseDsmWebviewMessage,
	renderDsmWebviewHtml,
} from '@/dsmHtml';
import type { DsmQueryState } from '@/dsmHtml';
import type { ArchitectureOverviewResponse, ConcreteImportEdge } from '@/protocol';

/** Runs the matrix panel and click-to-jump edge picker. */
export class DsmWebviewController implements vscode.Disposable {
	private panel: vscode.WebviewPanel | null = null;
	private folderUri: string | null = null;
	private query: DsmQueryState = { dsmDepth: 2, focus: '', cyclesOnly: false };
	private lastOverview: ArchitectureOverviewResponse | null = null;
	private refreshSeq = 0;
	private readonly disposables: Array<vscode.Disposable> = [];

	private readonly clients: WorkspaceClientManager;

	public constructor(clients: WorkspaceClientManager) {
		this.clients = clients;
		this.disposables.push(
			clients.onDidStateChange((ev) => {
				if (ev.change.kind === 'architecture' && this.panel && this.folderUri === ev.folderUri) {
					void this.refreshPanel();
				}
			}),
		);
	}

	public async open(folderUri?: string): Promise<void> {
		const targetFolder = folderUri ?? this.clients.activeFolderUri();
		if (targetFolder === null || targetFolder.length === 0) {
			void vscode.window.showInformationMessage('No active Kiban workspace folder found.');
			return;
		}
		this.folderUri = targetFolder;

		if (this.panel) {
			this.panel.reveal(vscode.ViewColumn.Active);
			await this.refreshPanel();
			return;
		}

		const panel = vscode.window.createWebviewPanel(
			'kiban.dsm',
			'Kiban Architecture Matrix',
			vscode.ViewColumn.Active,
			{
				enableScripts: true,
				retainContextWhenHidden: true,
			},
		);
		this.panel = panel;
		panel.onDidDispose(() => {
			if (this.panel === panel) {
				this.panel = null;
				this.lastOverview = null;
			}
		});
		panel.webview.onDidReceiveMessage((raw: unknown) => {
			void this.handleMessage(raw);
		});
		await this.refreshPanel();
	}

	private async refreshPanel(): Promise<void> {
		const panel = this.panel;
		const folderUri = this.folderUri;
		if (panel === null || folderUri === null) {
			return;
		}
		this.refreshSeq += 1;
		const seq = this.refreshSeq;
		const query = this.query;
		let overview: ArchitectureOverviewResponse | null;
		try {
			overview = await this.clients.getArchitectureOverview(folderUri, {
				dsmDepth: query.dsmDepth,
				...(query.focus.length > 0 ? { focus: query.focus } : null),
				cyclesOnly: query.cyclesOnly,
				force: true,
			});
		} catch (error) {
			if (seq === this.refreshSeq && this.panel === panel) {
				const msg = error instanceof Error ? error.message : String(error);
				void vscode.window.showErrorMessage(`Kiban matrix failed to load: ${msg}`);
			}
			return;
		}
		if (!overview || this.panel !== panel || seq !== this.refreshSeq) {
			return;
		}
		this.lastOverview = overview;
		const nonce = randomBytes(16).toString('hex');
		panel.webview.html = renderDsmWebviewHtml(overview, query, nonce);
	}

	private async handleMessage(raw: unknown): Promise<void> {
		let msg: ReturnType<typeof parseDsmWebviewMessage>;
		try {
			msg = parseDsmWebviewMessage(raw);
		} catch {
			return;
		}

		switch (msg.type) {
			case 'query':
				this.query = {
					dsmDepth: msg.dsmDepth,
					focus: msg.focus,
					cyclesOnly: msg.cyclesOnly,
				};
				await this.refreshPanel();
				return;
			case 'revealEdges':
				await this.revealCellEdges(msg.row, msg.col);
				return;
			case 'exportHtml':
				await this.exportStandaloneHtml();
				return;
		}
	}

	private async revealCellEdges(row: number, col: number): Promise<void> {
		const overview = this.lastOverview;
		if (!overview) {
			return;
		}
		const cell = findCellEdges(overview.dsm.cellEdges, row, col);
		if (!cell || cell.edges.length === 0) {
			void vscode.window.showInformationMessage('No concrete import lines found for this cell.');
			return;
		}
		if (cell.edges.length === 1) {
			const only = cell.edges[0];
			if (only) {
				await jumpToImportEdge(only);
			}
			return;
		}
		const items = cell.edges.map((edge) => ({
			...formatEdgeQuickPickLabel(edge),
			edge,
		}));
		const chosen = await vscode.window.showQuickPick(items, {
			placeHolder: `${cell.fromGroup} -> ${cell.toGroup} (${cell.edges.length} imports)`,
		});
		if (chosen) {
			await jumpToImportEdge(chosen.edge);
		}
	}

	private async exportStandaloneHtml(): Promise<void> {
		const html = this.lastOverview?.dsm.html;
		if (html === undefined || html.length === 0) {
			return;
		}
		const uri = await vscode.window.showSaveDialog({
			...(this.folderUri !== null
				? {
						defaultUri: vscode.Uri.joinPath(
							vscode.Uri.parse(this.folderUri),
							'kiban-architecture-matrix.html',
						),
					}
				: null),
			filters: { HTML: ['html'] },
		});
		if (!uri) {
			return;
		}
		try {
			await vscode.workspace.fs.writeFile(uri, new TextEncoder().encode(html));
			void vscode.window.showInformationMessage(`Exported Kiban matrix to ${uri.fsPath}`);
		} catch (error) {
			const msg = error instanceof Error ? error.message : String(error);
			void vscode.window.showErrorMessage(`Kiban failed to export matrix: ${msg}`);
		}
	}

	public dispose(): void {
		this.panel?.dispose();
		for (const d of this.disposables) {
			d.dispose();
		}
	}
}

async function jumpToImportEdge(edge: ConcreteImportEdge): Promise<void> {
	const zeroLine = Math.max(0, edge.line - 1);
	await openSourceLocation(edge.fromUri, new vscode.Range(zeroLine, 0, zeroLine, 0));
}
