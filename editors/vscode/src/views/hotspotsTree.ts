import { join } from 'node:path';
import * as vscode from 'vscode';
import type { WorkspaceClientManager } from '@/client';
import { buildHotspotChildNodes, buildHotspotRootNodes } from '@/views/treeModels';
import type { HotspotTreeNode } from '@/views/treeModels';

function resolveWorkspaceFileUri(folderUri: string, relPath: string): string {
	const base = vscode.Uri.parse(folderUri);
	return vscode.Uri.file(join(base.fsPath, relPath)).toString();
}

/** Lists shared helper hotspots and name clashes across modules. */
export class HotspotsTreeProvider
	implements vscode.TreeDataProvider<HotspotTreeNode>, vscode.Disposable
{
	private readonly changeEmitter = new vscode.EventEmitter<HotspotTreeNode | undefined | void>();
	private readonly disposables: Array<vscode.Disposable> = [];

	public readonly onDidChangeTreeData: vscode.Event<HotspotTreeNode | undefined | void> =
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

	public async getChildren(element?: HotspotTreeNode): Promise<Array<HotspotTreeNode>> {
		if (element) {
			return buildHotspotChildNodes(element);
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
		return buildHotspotRootNodes(inputs);
	}

	public getTreeItem(node: HotspotTreeNode): vscode.TreeItem {
		switch (node.tag) {
			case 'folder': {
				const item = new vscode.TreeItem(node.folderName, vscode.TreeItemCollapsibleState.Expanded);
				item.description = `${node.overview.hotspots.length} hotspots · ${node.overview.collisions.length} collisions`;
				item.iconPath = new vscode.ThemeIcon('folder-library');
				return item;
			}
			case 'section': {
				const count = node.section === 'hotspots' ? node.hotspots.length : node.collisions.length;
				const item = new vscode.TreeItem(
					node.label,
					count > 0
						? vscode.TreeItemCollapsibleState.Expanded
						: vscode.TreeItemCollapsibleState.Collapsed,
				);
				item.description = String(count);
				item.iconPath = new vscode.ThemeIcon(
					node.section === 'hotspots' ? 'flame' : 'symbol-namespace',
				);
				return item;
			}
			case 'hotspot': {
				const qualified =
					node.entry.container !== undefined &&
					node.entry.container !== null &&
					node.entry.container.length > 0
						? `${node.entry.container}::${node.entry.name}`
						: node.entry.name;
				const item = new vscode.TreeItem(qualified, vscode.TreeItemCollapsibleState.None);
				item.description = `${node.entry.callers} callers · ${node.entry.path}:${node.entry.line}`;
				item.tooltip = node.entry.signature;
				item.iconPath = new vscode.ThemeIcon('symbol-function');
				const zeroLine = Math.max(0, node.entry.line - 1);
				item.command = {
					command: 'kiban.openLocation',
					title: 'Open Hotspot Symbol',
					arguments: [
						resolveWorkspaceFileUri(node.folderUri, node.entry.path),
						new vscode.Range(zeroLine, 0, zeroLine, 0),
					],
				};
				return item;
			}
			case 'collision': {
				const item = new vscode.TreeItem(
					`${node.clash.left_name} <-> ${node.clash.right_name}`,
					vscode.TreeItemCollapsibleState.None,
				);
				item.description = `${node.clash.left_path}:${node.clash.left_line} vs ${node.clash.right_path}:${node.clash.right_line}`;
				item.tooltip = `Shared stems: ${node.clash.shared_stems.join(', ')} (score ${node.clash.score.toFixed(2)})`;
				item.iconPath = new vscode.ThemeIcon('warning');
				const zeroLine = Math.max(0, node.clash.left_line - 1);
				item.command = {
					command: 'kiban.openLocation',
					title: 'Open Colliding Symbol',
					arguments: [
						resolveWorkspaceFileUri(node.folderUri, node.clash.left_path),
						new vscode.Range(zeroLine, 0, zeroLine, 0),
					],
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
