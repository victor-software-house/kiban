import * as vscode from 'vscode';
import type { WorkspaceClientManager } from '@/client';
import { buildStatusBarPresentation } from '@/views/treeModels';

/** Displays workspace Kiban health score and trust state in the status bar. */
export class KibanStatusBar implements vscode.Disposable {
	private readonly item: vscode.StatusBarItem;
	private readonly disposables: Array<vscode.Disposable> = [];
	private refreshSeq = 0;

	private readonly clients: WorkspaceClientManager;

	public constructor(clients: WorkspaceClientManager) {
		this.clients = clients;
		this.item = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Left, 50);
		this.item.command = 'kiban.showQuickActions';
		this.disposables.push(
			this.item,
			clients.onDidStateChange(() => {
				void this.refresh();
			}),
			clients.onDidClientsChange(() => {
				void this.refresh();
			}),
			vscode.window.onDidChangeActiveTextEditor(() => {
				void this.refresh();
			}),
		);
	}

	public async refresh(): Promise<void> {
		this.refreshSeq += 1;
		const seq = this.refreshSeq;
		const folderUri = this.clients.activeFolderUri();
		if (folderUri === null) {
			this.item.hide();
			return;
		}
		const [overview, trust, duplicates] = await Promise.all([
			this.clients.getArchitectureOverview(folderUri).catch(() => null),
			this.clients.getTrustStatus(folderUri).catch(() => null),
			this.clients.getWorkspaceDuplicates(folderUri).catch(() => null),
		]);
		if (seq !== this.refreshSeq) {
			return;
		}
		const presentation = buildStatusBarPresentation(
			overview,
			trust,
			duplicates?.clusters.length ?? 0,
		);
		this.item.text = presentation.text;
		this.item.tooltip = presentation.tooltip;
		switch (presentation.tone) {
			case 'normal':
				this.item.backgroundColor = undefined;
				break;
			case 'warning':
				this.item.backgroundColor = new vscode.ThemeColor('statusBarItem.warningBackground');
				break;
			case 'error':
				this.item.backgroundColor = new vscode.ThemeColor('statusBarItem.errorBackground');
				break;
		}
		this.item.show();
	}

	public async showQuickActions(): Promise<void> {
		const folderUri = this.clients.activeFolderUri();
		const trust = folderUri !== null ? this.clients.getCachedTrust(folderUri) : null;
		const picks: Array<vscode.QuickPickItem & { command: string }> = [
			{
				label: '$(refresh) Refresh Kiban Workspace Views',
				description: 'Reload duplicates, architecture, and hotspots',
				command: 'kiban.refresh',
			},
			{
				label: '$(table) Open Architecture Matrix',
				description: 'Interactive dependency matrix with click-to-jump',
				command: 'kiban.openDsm',
			},
			{
				label: '$(files) Focus Duplicates Explorer',
				description: 'Open Kiban Duplicates view',
				command: 'kiban.views.duplicates.focus',
			},
			{
				label: '$(layers) Focus Architecture & Drift Explorer',
				description: 'Open Kiban Architecture view',
				command: 'kiban.views.architecture.focus',
			},
			{
				label: '$(flame) Focus Workspace Hotspots',
				description: 'Open shared utilities and collisions',
				command: 'kiban.views.map.focus',
			},
		];
		if (
			trust &&
			!trust.trusted &&
			(trust.pendingCallbacks.length > 0 || trust.pendingDynamicGrammars.length > 0)
		) {
			picks.unshift({
				label: '$(shield) Trust Current Workspace (`kiban trust`)',
				description: `${trust.pendingCallbacks.length} callbacks · ${trust.pendingDynamicGrammars.length} dynamic grammars pending`,
				command: 'kiban.runTrust',
			});
		}
		const chosen = await vscode.window.showQuickPick(picks, {
			placeHolder: 'Choose a Kiban action',
		});
		if (chosen) {
			await vscode.commands.executeCommand(chosen.command);
		}
	}

	public runTrustInTerminal(): void {
		const folderUri = this.clients.activeFolderUri();
		const folder =
			folderUri !== null
				? vscode.workspace.getWorkspaceFolder(vscode.Uri.parse(folderUri))
				: vscode.workspace.workspaceFolders?.[0];
		const binary = this.clients.binaryInfoFor(folderUri)?.executablePath ?? 'kiban';
		const task = new vscode.Task(
			{ type: 'shell' },
			folder ?? vscode.TaskScope.Workspace,
			'Kiban Trust',
			'kiban',
			new vscode.ShellExecution(
				{ value: binary, quoting: vscode.ShellQuoting.Strong },
				['trust'],
				folder ? { cwd: folder.uri.fsPath } : {},
			),
		);
		void vscode.tasks.executeTask(task);
	}

	public dispose(): void {
		for (const d of this.disposables) {
			d.dispose();
		}
	}
}
