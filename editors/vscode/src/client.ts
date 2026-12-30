import * as vscode from 'vscode';
import { LanguageClient, Trace, TransportKind } from 'vscode-languageclient/node';
import type { LanguageClientOptions, ServerOptions } from 'vscode-languageclient/node';
import { resolveKibanBinary } from '@/binary';
import { WorkspaceClientManagerCore } from '@/clientManagerCore';
import type { ClientHostAdapter, FolderStateChangeEvent, LspClientLike } from '@/clientManagerCore';
import { readKibanSettings, shouldActivateForFolder } from '@/config';
import type { KibanSettings } from '@/config';

export type { FolderStateChangeEvent };

function toLspTrace(mode: KibanSettings['traceServer']): Trace {
	switch (mode) {
		case 'off':
			return Trace.Off;
		case 'messages':
			return Trace.Messages;
		case 'verbose':
			return Trace.Verbose;
	}
}

async function promptLocateBinary(): Promise<void> {
	const picked = await vscode.window.showOpenDialog({
		canSelectFiles: true,
		canSelectFolders: false,
		canSelectMany: false,
		openLabel: 'Select kiban binary',
	});
	const file = picked?.[0];
	if (file === undefined) {
		return;
	}
	await vscode.workspace
		.getConfiguration('kiban')
		.update('path', file.fsPath, vscode.ConfigurationTarget.Global);
}

function createVscodeClientHostAdapter(
	context: vscode.ExtensionContext,
): ClientHostAdapter<vscode.WorkspaceFolder> {
	const watchers = new WeakMap<object, vscode.FileSystemWatcher>();
	const channels = new WeakMap<object, vscode.LogOutputChannel>();

	return {
		globalStoragePath: context.globalStorageUri.fsPath,
		getWorkspaceFolders: () => vscode.workspace.workspaceFolders ?? [],
		getWorkspaceFolderForUri: (uriString) =>
			vscode.workspace.getWorkspaceFolder(vscode.Uri.parse(uriString)),
		getActiveEditorUri: () => vscode.window.activeTextEditor?.document.uri.toString() ?? null,
		readSettings: (folder) => readKibanSettings(vscode.workspace.getConfiguration('kiban', folder)),
		shouldActivateFolder: (folderPath, settings) => shouldActivateForFolder(folderPath, settings),
		resolveBinary: (options) => resolveKibanBinary(options),
		createOutputChannel: () => {
			const channel = vscode.window.createOutputChannel('Kiban', { log: true });
			channels.set(channel, channel);
			return channel;
		},
		createEventEmitter: <T>() => new vscode.EventEmitter<T>(),
		createConfigWatcher: (folder) => {
			const watcher = vscode.workspace.createFileSystemWatcher(
				new vscode.RelativePattern(
					folder,
					'{kiban.luau,.config/kiban.luau,.config/kiban/**/*.luau,.kiban/**/*.luau,.kiban/baseline.toml,**/.kibanignore,**/*.md}',
				),
			);
			watchers.set(watcher, watcher);
			return watcher;
		},
		createLanguageClient: ({ folder, binaryPath, args, configWatcher, outputChannel }) => {
			const serverOptions: ServerOptions = {
				command: binaryPath,
				args: [...args],
				transport: TransportKind.stdio,
				options: { cwd: folder.uri.fsPath },
			};
			const realWatcher = watchers.get(configWatcher);
			const realChannel = channels.get(outputChannel);
			const clientOptions: LanguageClientOptions = {
				workspaceFolder: folder,
				documentSelector: [{ scheme: 'file', pattern: `${folder.uri.fsPath}/**/*` }],
				...(realChannel !== undefined ? { outputChannel: realChannel } : null),
				...(realWatcher !== undefined ? { synchronize: { fileEvents: [realWatcher] } } : null),
			};
			const client = new LanguageClient(
				`kiban-${folder.index}`,
				`Kiban (${folder.name})`,
				serverOptions,
				clientOptions,
			);
			const adapter: LspClientLike = {
				setTrace: (mode) => client.setTrace(toLspTrace(mode)),
				start: () => client.start(),
				stop: () => client.stop(),
				sendRequest: (method, params) => client.sendRequest<object | null>(method, params),
				onNotification: (method, handler) => {
					client.onNotification(method, handler);
				},
			};
			return adapter;
		},
		confirmDownload: async (tag, targetDir) => {
			const choice = await vscode.window.showInformationMessage(
				`Kiban binary not found. Download verified release ${tag} into ${targetDir}?`,
				'Download',
				'Locate binary...',
				'Cancel',
			);
			if (choice === 'Locate binary...') {
				return 'locate';
			}
			return choice === 'Download' ? 'download' : 'cancel';
		},
		promptMissingBinary: async () => {
			const action = await vscode.window.showWarningMessage(
				'Kiban CLI was not found on PATH, mise, or kiban.path.',
				'Locate binary...',
				'Disable',
			);
			if (action === 'Locate binary...') {
				await promptLocateBinary();
			} else if (action === 'Disable') {
				await vscode.workspace
					.getConfiguration('kiban')
					.update('enable', false, vscode.ConfigurationTarget.Workspace);
			}
		},
		promptLocateBinary,
		showErrorMessage: (message) => {
			void vscode.window.showErrorMessage(message);
		},
	};
}

/** Runs one `kiban lsp` server per open folder. */
export class WorkspaceClientManager
	extends WorkspaceClientManagerCore<vscode.WorkspaceFolder>
	implements vscode.Disposable
{
	public constructor(context: vscode.ExtensionContext, extensionVersion: string) {
		super(createVscodeClientHostAdapter(context), extensionVersion);
	}

	public readSettings(scope?: vscode.ConfigurationScope): KibanSettings {
		return readKibanSettings(vscode.workspace.getConfiguration('kiban', scope));
	}

	public folderForUri(uri: vscode.Uri): vscode.WorkspaceFolder | undefined {
		return this.folderForUriString(uri.toString());
	}
}
