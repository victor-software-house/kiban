import * as vscode from 'vscode';
import {
	LanguageClient,
	type LanguageClientOptions,
	type ServerOptions,
	Trace,
	TransportKind,
} from 'vscode-languageclient/node';
import { type ResolvedBinary, resolveKibanBinary } from '@/binary';
import { type KibanSettings, readKibanSettings, shouldActivateForFolder } from '@/config';
import {
	type ArchitectureOverviewResponse,
	type ClusterCompareResponse,
	type DuplicateGroupBy,
	METHOD_ARCHITECTURE_OVERVIEW,
	METHOD_CLUSTER_COMPARE,
	METHOD_TRUST_STATUS,
	METHOD_WORKSPACE_DUPLICATES,
	METHOD_WORKSPACE_STATE_CHANGED,
	parseArchitectureOverview,
	parseClusterCompare,
	parseTrustStatus,
	parseWorkspaceDuplicates,
	parseWorkspaceStateChanged,
	type TrustStatusResponse,
	type WorkspaceDuplicatesResponse,
	type WorkspaceStateChanged,
} from '@/protocol';

export interface FolderStateChangeEvent {
	folderUri: string;
	change: WorkspaceStateChanged;
}

interface FolderClientEntry {
	folder: vscode.WorkspaceFolder;
	client: LanguageClient;
	duplicatesCache: Map<DuplicateGroupBy, WorkspaceDuplicatesResponse>;
	architectureCache: ArchitectureOverviewResponse | null;
	trustCache: TrustStatusResponse | null;
}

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

/** Runs one `kiban lsp` server per open folder. */
export class WorkspaceClientManager implements vscode.Disposable {
	private readonly entries = new Map<string, FolderClientEntry>();
	private readonly outputChannel: vscode.LogOutputChannel;
	private readonly stateChangeEmitter = new vscode.EventEmitter<FolderStateChangeEvent>();
	private readonly clientsChangedEmitter = new vscode.EventEmitter<void>();
	private resolvedBinary: ResolvedBinary | null = null;
	private binaryPrompted = false;

	public readonly onDidStateChange: vscode.Event<FolderStateChangeEvent> =
		this.stateChangeEmitter.event;
	public readonly onDidClientsChange: vscode.Event<void> = this.clientsChangedEmitter.event;

	public constructor(
		private readonly context: vscode.ExtensionContext,
		private readonly extensionVersion: string,
	) {
		this.outputChannel = vscode.window.createOutputChannel('Kiban', { log: true });
	}

	public get folders(): vscode.WorkspaceFolder[] {
		return [...this.entries.values()].map((entry) => entry.folder);
	}

	public get binaryInfo(): ResolvedBinary | null {
		return this.resolvedBinary;
	}

	public readSettings(scope?: vscode.ConfigurationScope): KibanSettings {
		return readKibanSettings(vscode.workspace.getConfiguration('kiban', scope));
	}

	public folderForUri(uri: vscode.Uri): vscode.WorkspaceFolder | undefined {
		const workspaceFolder = vscode.workspace.getWorkspaceFolder(uri);
		if (workspaceFolder && this.entries.has(workspaceFolder.uri.toString())) {
			return workspaceFolder;
		}
		return this.entries.values().next().value?.folder;
	}

	public activeFolderUri(): string | null {
		const editorUri = vscode.window.activeTextEditor?.document.uri;
		if (editorUri) {
			const folder = this.folderForUri(editorUri);
			if (folder) {
				return folder.uri.toString();
			}
		}
		return this.entries.keys().next().value ?? null;
	}

	public async syncWorkspaceFolders(): Promise<void> {
		const currentFolders = vscode.workspace.workspaceFolders ?? [];
		const wanted = new Map<string, vscode.WorkspaceFolder>();
		for (const folder of currentFolders) {
			if (folder.uri.scheme !== 'file') {
				continue;
			}
			const settings = this.readSettings(folder);
			if (shouldActivateForFolder(folder.uri.fsPath, settings)) {
				wanted.set(folder.uri.toString(), folder);
			}
		}

		for (const key of Array.from(this.entries.keys())) {
			if (!wanted.has(key)) {
				await this.stopFolder(key);
			}
		}

		for (const [key, folder] of wanted) {
			if (!this.entries.has(key)) {
				await this.startFolder(folder);
			}
		}
		this.clientsChangedEmitter.fire();
	}

	public async restartAll(): Promise<void> {
		this.resolvedBinary = null;
		this.binaryPrompted = false;
		const keys = [...this.entries.keys()];
		for (const key of keys) {
			await this.stopFolder(key);
		}
		await this.syncWorkspaceFolders();
	}

	public invalidateAll(): void {
		for (const entry of this.entries.values()) {
			entry.duplicatesCache.clear();
			entry.architectureCache = null;
			entry.trustCache = null;
		}
		this.clientsChangedEmitter.fire();
	}

	public getCachedDuplicates(
		folderUri: string,
		groupBy: DuplicateGroupBy = 'roi',
	): WorkspaceDuplicatesResponse | null {
		return this.entries.get(folderUri)?.duplicatesCache.get(groupBy) ?? null;
	}

	public getCachedArchitecture(folderUri: string): ArchitectureOverviewResponse | null {
		return this.entries.get(folderUri)?.architectureCache ?? null;
	}

	public getCachedTrust(folderUri: string): TrustStatusResponse | null {
		return this.entries.get(folderUri)?.trustCache ?? null;
	}

	public async getWorkspaceDuplicates(
		folderUri: string,
		options: { groupBy?: DuplicateGroupBy; minTokens?: number; force?: boolean } = {},
	): Promise<WorkspaceDuplicatesResponse | null> {
		const entry = this.entries.get(folderUri);
		if (!entry) {
			return null;
		}
		const groupBy = options.groupBy ?? 'roi';
		if (!options.force && options.minTokens === undefined) {
			const cached = entry.duplicatesCache.get(groupBy);
			if (cached) {
				return cached;
			}
		}
		const raw = await entry.client.sendRequest<unknown>(METHOD_WORKSPACE_DUPLICATES, {
			groupBy,
			...(options.minTokens !== undefined ? { minTokens: options.minTokens } : {}),
		});
		const parsed = parseWorkspaceDuplicates(raw);
		if (options.minTokens === undefined) {
			entry.duplicatesCache.set(groupBy, parsed);
		}
		return parsed;
	}

	public async getClusterCompare(
		folderUri: string,
		params: {
			fingerprint: string;
			leftSiteIndex: number;
			rightSiteIndex: number;
			contextLines?: number;
		},
	): Promise<ClusterCompareResponse | null> {
		const entry = this.entries.get(folderUri);
		if (!entry) {
			return null;
		}
		const raw = await entry.client.sendRequest<unknown>(METHOD_CLUSTER_COMPARE, params);
		return parseClusterCompare(raw);
	}

	public async getArchitectureOverview(
		folderUri: string,
		params: {
			dsmDepth?: number;
			focus?: string;
			cyclesOnly?: boolean;
			force?: boolean;
		} = {},
	): Promise<ArchitectureOverviewResponse | null> {
		const entry = this.entries.get(folderUri);
		if (!entry) {
			return null;
		}
		const isDefaultQuery =
			params.dsmDepth === undefined &&
			params.focus === undefined &&
			params.cyclesOnly === undefined;
		if (!params.force && isDefaultQuery && entry.architectureCache) {
			return entry.architectureCache;
		}
		const raw = await entry.client.sendRequest<unknown>(METHOD_ARCHITECTURE_OVERVIEW, {
			...(params.dsmDepth !== undefined ? { dsmDepth: params.dsmDepth } : {}),
			...(params.focus !== undefined ? { focus: params.focus } : {}),
			...(params.cyclesOnly !== undefined ? { cyclesOnly: params.cyclesOnly } : {}),
		});
		const parsed = parseArchitectureOverview(raw);
		if (isDefaultQuery) {
			entry.architectureCache = parsed;
		}
		return parsed;
	}

	public async getTrustStatus(
		folderUri: string,
		force = false,
	): Promise<TrustStatusResponse | null> {
		const entry = this.entries.get(folderUri);
		if (!entry) {
			return null;
		}
		if (!force && entry.trustCache) {
			return entry.trustCache;
		}
		const raw = await entry.client.sendRequest<unknown>(METHOD_TRUST_STATUS, {});
		const parsed = parseTrustStatus(raw);
		entry.trustCache = parsed;
		return parsed;
	}

	private async ensureBinary(folder: vscode.WorkspaceFolder): Promise<ResolvedBinary | null> {
		if (this.resolvedBinary) {
			return this.resolvedBinary;
		}
		const settings = this.readSettings(folder);
		try {
			const resolved = await resolveKibanBinary({
				configuredPath: settings.path,
				workspaceDir: folder.uri.fsPath,
				globalStorageDir: this.context.globalStorageUri.fsPath,
				extensionVersion: this.extensionVersion,
				autoDownload: settings.autoDownload,
				confirmDownload: async (tag, targetDir) => {
					const choice = await vscode.window.showInformationMessage(
						`Kiban binary not found. Download verified release ${tag} into ${targetDir}?`,
						'Download',
						'Locate binary...',
						'Cancel',
					);
					if (choice === 'Locate binary...') {
						await this.promptLocateBinary();
						return false;
					}
					return choice === 'Download';
				},
			});
			if (resolved) {
				this.resolvedBinary = resolved;
				this.outputChannel.appendLine(
					`[kiban] using binary ${resolved.executablePath} (source: ${resolved.source})`,
				);
				return resolved;
			}
		} catch (err) {
			const msg = err instanceof Error ? err.message : String(err);
			this.outputChannel.appendLine(`[kiban] binary resolution failed: ${msg}`);
			void vscode.window.showErrorMessage(`Kiban failed to locate binary: ${msg}`);
			return null;
		}

		if (!this.binaryPrompted) {
			this.binaryPrompted = true;
			const action = await vscode.window.showWarningMessage(
				'Kiban CLI was not found on PATH, mise, or kiban.path.',
				'Locate binary...',
				'Disable',
			);
			if (action === 'Locate binary...') {
				await this.promptLocateBinary();
			} else if (action === 'Disable') {
				await vscode.workspace
					.getConfiguration('kiban')
					.update('enable', false, vscode.ConfigurationTarget.Workspace);
			}
		}
		return null;
	}

	private async promptLocateBinary(): Promise<void> {
		const picked = await vscode.window.showOpenDialog({
			canSelectFiles: true,
			canSelectFolders: false,
			canSelectMany: false,
			openLabel: 'Select kiban binary',
		});
		const file = picked?.[0];
		if (!file) {
			return;
		}
		await vscode.workspace
			.getConfiguration('kiban')
			.update('path', file.fsPath, vscode.ConfigurationTarget.Global);
		await this.restartAll();
	}

	private async startFolder(folder: vscode.WorkspaceFolder): Promise<void> {
		const binary = await this.ensureBinary(folder);
		if (!binary) {
			return;
		}
		const settings = this.readSettings(folder);
		const args = ['lsp', '--dir', folder.uri.fsPath];
		if (settings.externalBridge === 'off') {
			args.push('--no-lsp');
		}
		const serverOptions: ServerOptions = {
			command: binary.executablePath,
			args,
			transport: TransportKind.stdio,
			options: { cwd: folder.uri.fsPath },
		};
		const clientOptions: LanguageClientOptions = {
			workspaceFolder: folder,
			documentSelector: [{ scheme: 'file', pattern: `${folder.uri.fsPath}/**/*` }],
			outputChannel: this.outputChannel,
			synchronize: {
				fileEvents: [
					vscode.workspace.createFileSystemWatcher(
						new vscode.RelativePattern(
							folder,
							'{kiban.luau,.config/kiban.luau,.config/kiban/**/*.luau,.kiban/**/*.luau,**/.kibanignore}',
						),
					),
				],
			},
		};
		const client = new LanguageClient(
			`kiban-${folder.index}`,
			`Kiban (${folder.name})`,
			serverOptions,
			clientOptions,
		);
		await client.setTrace(toLspTrace(settings.traceServer));
		const folderKey = folder.uri.toString();
		const entry: FolderClientEntry = {
			folder,
			client,
			duplicatesCache: new Map(),
			architectureCache: null,
			trustCache: null,
		};
		this.entries.set(folderKey, entry);

		await client.start();
		client.onNotification(METHOD_WORKSPACE_STATE_CHANGED, (raw: unknown) => {
			try {
				const change = parseWorkspaceStateChanged(raw);
				switch (change.kind) {
					case 'duplicates':
						entry.duplicatesCache.clear();
						break;
					case 'architecture':
						entry.architectureCache = null;
						break;
					case 'trust':
						entry.trustCache = null;
						break;
				}
				this.stateChangeEmitter.fire({ folderUri: folderKey, change });
			} catch (err) {
				const msg = err instanceof Error ? err.message : String(err);
				this.outputChannel.appendLine(`[kiban] ignored malformed state event: ${msg}`);
			}
		});
	}

	private async stopFolder(folderKey: string): Promise<void> {
		const entry = this.entries.get(folderKey);
		if (!entry) {
			return;
		}
		this.entries.delete(folderKey);
		try {
			await entry.client.stop();
		} catch (err) {
			const msg = err instanceof Error ? err.message : String(err);
			this.outputChannel.appendLine(`[kiban] error stopping client ${folderKey}: ${msg}`);
		}
	}

	public async stopAll(): Promise<void> {
		const keys = [...this.entries.keys()];
		for (const key of keys) {
			await this.stopFolder(key);
		}
	}

	public dispose(): void {
		void this.stopAll();
		this.stateChangeEmitter.dispose();
		this.clientsChangedEmitter.dispose();
		this.outputChannel.dispose();
	}
}
