import * as vscode from 'vscode';
import type { WorkspaceClientManager } from '@/client';
import type { DuplicateGroupBy } from '@/protocol';
import {
	buildDuplicateChildNodes,
	buildDuplicateRootNodes,
	formatClusterDescription,
	formatClusterLabel,
	formatSiteLabel,
} from '@/views/treeModels';
import type { DuplicateTreeNode } from '@/views/treeModels';

/** Lists workspace clone groups sorted by saved lines, tier, or path. */
export class DuplicatesTreeProvider
	implements vscode.TreeDataProvider<DuplicateTreeNode>, vscode.Disposable
{
	private readonly changeEmitter = new vscode.EventEmitter<DuplicateTreeNode | undefined | void>();
	private readonly disposables: Array<vscode.Disposable> = [];
	private groupBy: DuplicateGroupBy = 'roi';

	public readonly onDidChangeTreeData: vscode.Event<DuplicateTreeNode | undefined | void> =
		this.changeEmitter.event;

	private readonly clients: WorkspaceClientManager;

	public constructor(clients: WorkspaceClientManager) {
		this.clients = clients;
		this.disposables.push(
			clients.onDidStateChange((ev) => {
				if (ev.change.kind === 'duplicates') {
					this.refresh();
				}
			}),
			clients.onDidClientsChange(() => this.refresh()),
		);
	}

	public setGroupBy(mode: DuplicateGroupBy): void {
		if (this.groupBy === mode) {
			return;
		}
		this.groupBy = mode;
		this.refresh();
	}

	public refresh(): void {
		this.changeEmitter.fire();
	}

	public async getChildren(element?: DuplicateTreeNode): Promise<Array<DuplicateTreeNode>> {
		if (element) {
			return buildDuplicateChildNodes(element);
		}
		const folders = this.clients.folders;
		const inputs = await Promise.all(
			folders.map(async (folder) => {
				const folderUri = folder.uri.toString();
				const data = await this.clients.getWorkspaceDuplicates(folderUri, {
					groupBy: this.groupBy,
				});
				return {
					folderUri,
					folderName: folder.name,
					data,
				};
			}),
		);
		return buildDuplicateRootNodes(inputs);
	}

	public getTreeItem(node: DuplicateTreeNode): vscode.TreeItem {
		switch (node.tag) {
			case 'folder': {
				const item = new vscode.TreeItem(node.folderName, vscode.TreeItemCollapsibleState.Expanded);
				item.description = `${node.clusterCount} clusters · ~${node.savingsLines} lines`;
				item.iconPath = new vscode.ThemeIcon('folder-library');
				return item;
			}
			case 'cluster': {
				const item = new vscode.TreeItem(
					formatClusterLabel(node.cluster),
					vscode.TreeItemCollapsibleState.Collapsed,
				);
				item.description = formatClusterDescription(node.cluster);
				item.contextValue = 'kiban.cluster';
				item.iconPath = new vscode.ThemeIcon('files');
				item.tooltip = `${node.cluster.fingerprint} (${node.cluster.maxTokens} tokens · ${node.cluster.maxLines} lines)`;
				return item;
			}
			case 'site': {
				const item = new vscode.TreeItem(
					formatSiteLabel(node.site),
					vscode.TreeItemCollapsibleState.None,
				);
				item.description = node.site.preview;
				item.contextValue = 'kiban.site';
				item.iconPath = new vscode.ThemeIcon('diff');
				item.tooltip = `${node.site.path}:${node.site.line}-${node.site.endLine} (${node.site.tokens} tokens)`;
				const peerIdx = node.siteIndex === 0 ? 1 : 0;
				item.command = {
					command: 'kiban.diff.compareCluster',
					title: 'Compare Duplicate Sites',
					arguments: [node.folderUri, node.cluster.fingerprint, node.siteIndex, peerIdx],
				};
				return item;
			}
			case 'empty': {
				const item = new vscode.TreeItem(node.message, vscode.TreeItemCollapsibleState.None);
				item.iconPath = new vscode.ThemeIcon('info');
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
