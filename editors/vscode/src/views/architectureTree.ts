import * as vscode from 'vscode';
import type { WorkspaceClientManager } from '@/client';
import { formatCycleBreakerDescription } from '@/cycleBreaker';
import { buildArchChildNodes, buildArchRootNodes } from '@/views/treeModels';
import type { ArchTreeNode } from '@/views/treeModels';

function iconForSection(section: 'layers' | 'cycles' | 'drift' | 'reachability'): vscode.ThemeIcon {
	switch (section) {
		case 'layers':
			return new vscode.ThemeIcon('layers');
		case 'cycles':
			return new vscode.ThemeIcon('sync');
		case 'drift':
			return new vscode.ThemeIcon('pulse');
		case 'reachability':
			return new vscode.ThemeIcon('symbol-reference');
	}
}

/** Lists health scores, layer rules, cycles, drift, and dead code. */
export class ArchitectureTreeProvider
	implements vscode.TreeDataProvider<ArchTreeNode>, vscode.Disposable
{
	private readonly changeEmitter = new vscode.EventEmitter<ArchTreeNode | undefined | void>();
	private readonly disposables: Array<vscode.Disposable> = [];

	public readonly onDidChangeTreeData: vscode.Event<ArchTreeNode | undefined | void> =
		this.changeEmitter.event;

	private readonly clients: WorkspaceClientManager;

	public constructor(clients: WorkspaceClientManager) {
		this.clients = clients;
		this.disposables.push(
			clients.onDidStateChange((ev) => {
				if (ev.change.kind === 'architecture') {
					this.refresh();
				}
			}),
			clients.onDidClientsChange(() => this.refresh()),
		);
	}

	public refresh(): void {
		this.changeEmitter.fire();
	}

	public async getChildren(element?: ArchTreeNode): Promise<Array<ArchTreeNode>> {
		if (element) {
			return buildArchChildNodes(element);
		}
		const folders = this.clients.folders;
		const inputs = await Promise.all(
			folders.map(async (folder) => {
				const folderUri = folder.uri.toString();
				const overview = await this.clients.getArchitectureOverview(folderUri);
				return {
					folderUri,
					folderName: folder.name,
					overview,
				};
			}),
		);
		return buildArchRootNodes(inputs);
	}

	public getTreeItem(node: ArchTreeNode): vscode.TreeItem {
		switch (node.tag) {
			case 'folder': {
				const item = new vscode.TreeItem(node.folderName, vscode.TreeItemCollapsibleState.Expanded);
				item.description = `health ${node.overview.healthScore.toFixed(1)}`;
				item.iconPath = new vscode.ThemeIcon('folder-library');
				return item;
			}
			case 'health': {
				const item = new vscode.TreeItem(
					`Health Score: ${node.score.toFixed(1)} / 100`,
					vscode.TreeItemCollapsibleState.Collapsed,
				);
				item.iconPath = new vscode.ThemeIcon('heart');
				return item;
			}
			case 'pillar': {
				const item = new vscode.TreeItem(
					`${node.pillar.name}: ${node.pillar.score.toFixed(1)}`,
					vscode.TreeItemCollapsibleState.None,
				);
				item.description = `coverage ${Math.round(node.pillar.coverage_ratio * 100)}%`;
				item.iconPath = new vscode.ThemeIcon('graph');
				return item;
			}
			case 'section': {
				const state =
					node.count > 0
						? vscode.TreeItemCollapsibleState.Expanded
						: vscode.TreeItemCollapsibleState.Collapsed;
				const item = new vscode.TreeItem(node.label, state);
				item.description = String(node.count);
				item.iconPath = iconForSection(node.section);
				return item;
			}
			case 'finding': {
				const line = node.finding.span.line;
				const item = new vscode.TreeItem(
					`${node.finding.path}:${line}`,
					vscode.TreeItemCollapsibleState.None,
				);
				item.description = node.finding.message;
				item.tooltip = `[${node.finding.rule_id}] ${node.finding.message}`;
				item.iconPath = new vscode.ThemeIcon(
					node.finding.severity === 'error' ? 'error' : 'warning',
				);
				const range = new vscode.Range(
					new vscode.Position(node.finding.range.start.line, node.finding.range.start.character),
					new vscode.Position(node.finding.range.end.line, node.finding.range.end.character),
				);
				item.command = {
					command: 'kiban.openLocation',
					title: 'Open Finding',
					arguments: [node.finding.uri, range],
				};
				return item;
			}
			case 'cycle': {
				const item = new vscode.TreeItem(
					`Cycle #${node.index + 1} (${node.cycle.members.length} modules)`,
					vscode.TreeItemCollapsibleState.Collapsed,
				);
				item.description = `${node.cycle.breakerEdges.length} cut suggestions`;
				item.iconPath = new vscode.ThemeIcon('sync');
				return item;
			}
			case 'cycleMember': {
				const item = new vscode.TreeItem(node.path, vscode.TreeItemCollapsibleState.None);
				item.iconPath = new vscode.ThemeIcon('file-code');
				item.command = {
					command: 'kiban.openLocation',
					title: 'Open Cycle Module',
					arguments: [node.uri],
				};
				return item;
			}
			case 'cycleBreaker': {
				const item = new vscode.TreeItem(
					`Break edge: ${node.edge.fromPath} -> ${node.edge.toPath}`,
					vscode.TreeItemCollapsibleState.None,
				);
				item.contextValue = 'kiban.cycleBreaker';
				const desc = formatCycleBreakerDescription(node.target);
				if (desc !== undefined) {
					item.description = desc;
					item.tooltip = `${node.edge.fromPath}:${node.target.fromLine ?? 1} -> ${node.edge.toPath} (${desc})`;
				} else {
					item.tooltip = `${node.edge.fromPath} -> ${node.edge.toPath}`;
				}
				item.iconPath = new vscode.ThemeIcon('debug-disconnect');
				item.command = {
					command: 'kiban.openCycleBreakerDiff',
					title: 'Open Cycle Breaker Side-by-Side',
					arguments: [node],
				};
				return item;
			}
			case 'empty': {
				const item = new vscode.TreeItem(node.message, vscode.TreeItemCollapsibleState.None);
				item.iconPath = new vscode.ThemeIcon('check');
				return item;
			}
		}
	}

	public dispose(): void {
		this.changeEmitter.dispose();
		for (const d of this.disposables) {
			d.dispose();
		}
	}
}
