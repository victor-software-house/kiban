import * as vscode from 'vscode';
import * as z from 'zod';
import { WorkspaceClientManager } from '@/client';
import { KIBAN_CLONE_SCHEME } from '@/cloneUri';
import { DuplicateCodeLensProvider } from '@/codeLens';
import { CloneDiffController, KibanCloneContentProvider, openSourceLocation } from '@/diffViewer';
import type { ExtractTarget } from '@/diffViewer';
import { DsmWebviewController } from '@/dsmWebview';
import { RangeSchema } from '@/protocol';
import { KibanStatusBar } from '@/statusBar';
import {
	baselineDuplicateCluster,
	ignoreDuplicateNode,
	openCycleBreakerSideBySide,
} from '@/suppressionCommands';
import { parseDuplicateNodeArg } from '@/suppressionEdits';
import { ArchitectureTreeProvider } from '@/views/architectureTree';
import { DuplicatesTreeProvider } from '@/views/duplicatesTree';
import { HotspotsTreeProvider } from '@/views/hotspotsTree';

const FALLBACK_EXTENSION_VERSION = '0.1.0-rc.17';

const ExtensionManifestSchema = z.object({
	version: z.string().min(1),
});

const DirectCompareArgsSchema = z.object({
	folderUri: z.string().min(1),
	fingerprint: z.string().min(1),
	leftSiteIndex: z.int().nonnegative().default(0),
	rightSiteIndex: z.int().nonnegative().default(1),
});

const DirectExtractTargetSchema = z.object({
	uriString: z.string().min(1),
	range: RangeSchema,
});

const DirectLocationUriSchema = z.string().min(1);

let activeManager: WorkspaceClientManager | null = null;

/** Starts Kiban in this editor. */
export async function activate(context: vscode.ExtensionContext): Promise<void> {
	const manifestParsed = ExtensionManifestSchema.safeParse(context.extension.packageJSON);
	const extensionVersion = manifestParsed.success
		? manifestParsed.data.version
		: FALLBACK_EXTENSION_VERSION;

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
				fingerprint?: unknown,
				leftSiteIndex?: unknown,
				rightSiteIndex?: unknown,
			) => {
				const direct = DirectCompareArgsSchema.safeParse({
					folderUri: first,
					fingerprint,
					leftSiteIndex,
					rightSiteIndex,
				});
				if (direct.success) {
					await diffController.openClusterDiff(
						direct.data.folderUri,
						direct.data.fingerprint,
						direct.data.leftSiteIndex,
						direct.data.rightSiteIndex,
					);
					return;
				}
				const node = parseDuplicateNodeArg(first);
				if (node === null) {
					return;
				}
				switch (node.tag) {
					case 'cluster':
						await diffController.openClusterDiff(node.folderUri, node.cluster.fingerprint, 0, 1);
						return;
					case 'site': {
						const peer = node.siteIndex === 0 ? 1 : 0;
						await diffController.openClusterDiff(
							node.folderUri,
							node.cluster.fingerprint,
							node.siteIndex,
							peer,
						);
						return;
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
			const node = parseDuplicateNodeArg(arg);
			if (node !== null) {
				const site = node.tag === 'site' ? node.site : node.cluster.sites[0];
				if (site !== undefined) {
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
			const directTarget = DirectExtractTargetSchema.safeParse(arg);
			if (directTarget.success) {
				await diffController.previewExtract({
					uri: vscode.Uri.parse(directTarget.data.uriString),
					range: new vscode.Range(
						new vscode.Position(
							directTarget.data.range.start.line,
							directTarget.data.range.start.character,
						),
						new vscode.Position(
							directTarget.data.range.end.line,
							directTarget.data.range.end.character,
						),
					),
				});
				return;
			}
			await diffController.previewExtract();
		}),
		vscode.commands.registerCommand(
			'kiban.openLocation',
			async (uriOrNode: unknown, range?: vscode.Range) => {
				const directUri = DirectLocationUriSchema.safeParse(uriOrNode);
				if (directUri.success) {
					await openSourceLocation(directUri.data, range);
					return;
				}
				const node = parseDuplicateNodeArg(uriOrNode);
				if (node !== null && node.tag === 'site') {
					const siteRange = new vscode.Range(
						new vscode.Position(node.site.range.start.line, node.site.range.start.character),
						new vscode.Position(node.site.range.end.line, node.site.range.end.character),
					);
					await openSourceLocation(node.site.uri, siteRange);
				}
			},
		),
		vscode.commands.registerCommand('kiban.baselineCluster', (arg?: unknown) =>
			baselineDuplicateCluster(arg),
		),
		vscode.commands.registerCommand('kiban.ignoreSite', (arg?: unknown) =>
			ignoreDuplicateNode(arg),
		),
		vscode.commands.registerCommand('kiban.ignoreCluster', (arg?: unknown) =>
			ignoreDuplicateNode(arg),
		),
		vscode.commands.registerCommand('kiban.openCycleBreakerDiff', (arg?: unknown) =>
			openCycleBreakerSideBySide(clients, arg),
		),
	);

	await clients.syncWorkspaceFolders();
	await statusBar.refresh();
}

/** Stops Kiban and all open servers. */
export async function deactivate(): Promise<void> {
	const manager = activeManager;
	activeManager = null;
	if (manager !== null) {
		await manager.stopAll();
	}
}
