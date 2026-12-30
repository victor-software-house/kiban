import * as vscode from 'vscode';
import { WorkspaceClientManager } from '@/client';
import { KIBAN_CLONE_SCHEME } from '@/cloneUri';
import { DuplicateCodeLensProvider } from '@/codeLens';
import {
	CloneDiffController,
	type ExtractTarget,
	KibanCloneContentProvider,
	openSourceLocation,
} from '@/diffViewer';
import { DsmWebviewController } from '@/dsmWebview';
import { KibanStatusBar } from '@/statusBar';
import { ArchitectureTreeProvider } from '@/views/architectureTree';
import { DuplicatesTreeProvider } from '@/views/duplicatesTree';
import { HotspotsTreeProvider } from '@/views/hotspotsTree';
import type { DuplicateTreeNode } from '@/views/treeModels';

const FALLBACK_EXTENSION_VERSION = '0.1.0-rc.11';

let activeManager: WorkspaceClientManager | null = null;

function isDuplicateTreeNode(value: unknown): value is DuplicateTreeNode {
	return (
		typeof value === 'object' && value !== null && 'tag' in value && typeof value.tag === 'string'
	);
}

/** Starts Kiban in this editor. */
export async function activate(context: vscode.ExtensionContext): Promise<void> {
	const rawVersion: unknown = context.extension.packageJSON?.version;
	const extensionVersion = typeof rawVersion === 'string' ? rawVersion : FALLBACK_EXTENSION_VERSION;

	const clients = new WorkspaceClientManager(context, extensionVersion);
	activeManager = clients;

	const contentProvider = new KibanCloneContentProvider(clients);
	const diffController = new CloneDiffController(clients, contentProvider);
	const dsmController = new DsmWebviewController(clients);
	const codeLensProvider = new DuplicateCodeLensProvider(clients);
	const duplicatesTree = new DuplicatesTreeProvider(clients);
	const architectureTree = new ArchitectureTreeProvider(clients);
	const hotspotsTree = new HotspotsTreeProvider(clients);
	const statusBar = new KibanStatusBar(clients);

	context.subscriptions.push(
		clients,
		contentProvider,
		diffController,
		dsmController,
		codeLensProvider,
		duplicatesTree,
		architectureTree,
		hotspotsTree,
		statusBar,
		vscode.workspace.registerTextDocumentContentProvider(KIBAN_CLONE_SCHEME, contentProvider),
		vscode.languages.registerCodeLensProvider({ scheme: 'file' }, codeLensProvider),
		vscode.window.registerTreeDataProvider('kiban.views.duplicates', duplicatesTree),
		vscode.window.registerTreeDataProvider('kiban.views.architecture', architectureTree),
		vscode.window.registerTreeDataProvider('kiban.views.map', hotspotsTree),
		vscode.workspace.onDidChangeWorkspaceFolders(() => {
			void clients.syncWorkspaceFolders();
		}),
		vscode.workspace.onDidChangeConfiguration((ev) => {
			if (
				ev.affectsConfiguration('kiban.path') ||
				ev.affectsConfiguration('kiban.enable') ||
				ev.affectsConfiguration('kiban.enableWithoutConfig') ||
				ev.affectsConfiguration('kiban.lsp.externalBridge') ||
				ev.affectsConfiguration('kiban.trace.server')
			) {
				void clients.restartAll();
				return;
			}
			if (ev.affectsConfiguration('kiban.codeLens.duplicates')) {
				codeLensProvider.refresh();
			}
		}),
		vscode.commands.registerCommand('kiban.refresh', () => {
			clients.invalidateAll();
			duplicatesTree.refresh();
			architectureTree.refresh();
			hotspotsTree.refresh();
			codeLensProvider.refresh();
			void statusBar.refresh();
		}),
		vscode.commands.registerCommand('kiban.showQuickActions', () => statusBar.showQuickActions()),
		vscode.commands.registerCommand('kiban.openDsm', () => dsmController.open()),
		vscode.commands.registerCommand('kiban.runTrust', () => {
			statusBar.runTrustInTerminal();
		}),
		vscode.commands.registerCommand('kiban.duplicates.sortByRoi', () => {
			duplicatesTree.setGroupBy('roi');
		}),
		vscode.commands.registerCommand('kiban.duplicates.sortByTier', () => {
			duplicatesTree.setGroupBy('tier');
		}),
		vscode.commands.registerCommand('kiban.duplicates.sortByPath', () => {
			duplicatesTree.setGroupBy('path');
		}),
		vscode.commands.registerCommand(
			'kiban.diff.compareCluster',
			async (
				first: unknown,
				fingerprint?: string,
				leftSiteIndex?: number,
				rightSiteIndex?: number,
			) => {
				if (typeof first === 'string' && typeof fingerprint === 'string') {
					await diffController.openClusterDiff(
						first,
						fingerprint,
						leftSiteIndex ?? 0,
						rightSiteIndex ?? 1,
					);
					return;
				}
				if (isDuplicateTreeNode(first)) {
					if (first.tag === 'cluster') {
						await diffController.openClusterDiff(first.folderUri, first.cluster.fingerprint, 0, 1);
					} else if (first.tag === 'site') {
						const peer = first.siteIndex === 0 ? 1 : 0;
						await diffController.openClusterDiff(
							first.folderUri,
							first.cluster.fingerprint,
							first.siteIndex,
							peer,
						);
					}
				}
			},
		),
		vscode.commands.registerCommand('kiban.diff.toggleContext', () =>
			diffController.toggleContext(),
		),
		vscode.commands.registerCommand('kiban.diff.jumpLeft', () => diffController.jumpToSide('left')),
		vscode.commands.registerCommand('kiban.diff.jumpRight', () =>
			diffController.jumpToSide('right'),
		),
		vscode.commands.registerCommand('kiban.diff.cyclePeer', () => diffController.cyclePeer()),
		vscode.commands.registerCommand('kiban.diff.previewExtract', async (arg?: unknown) => {
			if (isDuplicateTreeNode(arg)) {
				const site =
					arg.tag === 'site' ? arg.site : arg.tag === 'cluster' ? arg.cluster.sites[0] : undefined;
				if (site) {
					const target: ExtractTarget = {
						uri: vscode.Uri.parse(site.uri),
						range: new vscode.Range(
							new vscode.Position(site.range.start.line, site.range.start.character),
							new vscode.Position(site.range.end.line, site.range.end.character),
						),
					};
					await diffController.previewExtract(target);
					return;
				}
			}
			if (
				typeof arg === 'object' &&
				arg !== null &&
				'uri' in arg &&
				'range' in arg &&
				arg.uri instanceof vscode.Uri &&
				arg.range instanceof vscode.Range
			) {
				await diffController.previewExtract({ uri: arg.uri, range: arg.range });
				return;
			}
			await diffController.previewExtract();
		}),
		vscode.commands.registerCommand(
			'kiban.openLocation',
			async (uriOrNode: unknown, range?: vscode.Range) => {
				if (typeof uriOrNode === 'string') {
					await openSourceLocation(uriOrNode, range);
					return;
				}
				if (isDuplicateTreeNode(uriOrNode) && uriOrNode.tag === 'site') {
					const siteRange = new vscode.Range(
						new vscode.Position(
							uriOrNode.site.range.start.line,
							uriOrNode.site.range.start.character,
						),
						new vscode.Position(uriOrNode.site.range.end.line, uriOrNode.site.range.end.character),
					);
					await openSourceLocation(uriOrNode.site.uri, siteRange);
				}
			},
		),
	);

	await clients.syncWorkspaceFolders();
	await statusBar.refresh();
}

/** Stops Kiban and all open servers. */
export async function deactivate(): Promise<void> {
	const manager = activeManager;
	activeManager = null;
	if (manager) {
		await manager.stopAll();
	}
}
