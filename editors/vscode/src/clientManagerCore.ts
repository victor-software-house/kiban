import type { BinaryResolveOptions, ResolvedBinary } from '@/binary';
import type { KibanSettings } from '@/config';
import {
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
} from '@/protocol';
import type {
	ArchitectureOverviewResponse,
	ClusterCompareResponse,
	DuplicateGroupBy,
	TrustStatusResponse,
	WorkspaceDuplicatesResponse,
	WorkspaceStateChanged,
} from '@/protocol';

export interface FolderStateChangeEvent {
	folderUri: string;
	change: WorkspaceStateChanged;
}

export interface DisposableLike {
	dispose(): void;
}

export type EventSubscribe<T> = (listener: (event: T) => void) => DisposableLike;

export interface EventEmitterLike<T> extends DisposableLike {
	readonly event: EventSubscribe<T>;
	fire(data: T): void;
}

export interface OutputChannelLike extends DisposableLike {
	appendLine(value: string): void;
}

export interface UriLike {
	readonly scheme: string;
	readonly fsPath: string;
	toString(): string;
}

export interface WorkspaceFolderLike {
	readonly index: number;
	readonly name: string;
	readonly uri: UriLike;
}

export interface LspClientLike {
	setTrace(mode: KibanSettings['traceServer']): Promise<void>;
	start(): Promise<void>;
	stop(): Promise<void>;
	sendRequest(method: string, params: unknown): Promise<object | null>;
	onNotification(method: string, handler: (params: unknown) => void): void;
}

export interface CreateLanguageClientParams<TFolder extends WorkspaceFolderLike> {
	folder: TFolder;
	binaryPath: string;
	args: ReadonlyArray<string>;
	configWatcher: DisposableLike;
	outputChannel: OutputChannelLike;
}

export interface ClientHostAdapter<TFolder extends WorkspaceFolderLike> {
	readonly globalStoragePath: string;
	getWorkspaceFolders(): ReadonlyArray<TFolder>;
	getWorkspaceFolderForUri(uriString: string): TFolder | undefined;
	getActiveEditorUri(): string | null;
	readSettings(folder?: TFolder): KibanSettings;
	shouldActivateFolder(folderPath: string, settings: KibanSettings): boolean;
	resolveBinary(options: BinaryResolveOptions): Promise<ResolvedBinary | null>;
	createOutputChannel(): OutputChannelLike;
	createEventEmitter<T>(): EventEmitterLike<T>;
	createConfigWatcher(folder: TFolder): DisposableLike;
	createLanguageClient(params: CreateLanguageClientParams<TFolder>): LspClientLike;
	confirmDownload(tag: string, targetDir: string): Promise<'download' | 'locate' | 'cancel'>;
	promptMissingBinary(): Promise<void>;
	promptLocateBinary(): Promise<void>;
	showErrorMessage(message: string): void;
}

interface FolderClientEntry<TFolder extends WorkspaceFolderLike> {
	folder: TFolder;
	client: LspClientLike;
	configWatcher: DisposableLike;
	duplicatesGeneration: number;
	duplicatesCache: Map<DuplicateGroupBy, WorkspaceDuplicatesResponse>;
	duplicatesInFlight: Map<DuplicateGroupBy, Promise<WorkspaceDuplicatesResponse>>;
	architectureGeneration: number;
	architectureCache: ArchitectureOverviewResponse | null;
	architectureInFlight: Promise<ArchitectureOverviewResponse> | null;
	trustGeneration: number;
	trustCache: TrustStatusResponse | null;
	trustInFlight: Promise<TrustStatusResponse> | null;
}

/** Runs one `kiban lsp` server and cache per open folder. */
export class WorkspaceClientManagerCore<
	TFolder extends WorkspaceFolderLike,
> implements DisposableLike {
	private readonly entries = new Map<string, FolderClientEntry<TFolder>>();
	private readonly resolvedBinaries = new Map<string, ResolvedBinary>();
	private readonly outputChannel: OutputChannelLike;
	private readonly stateChangeEmitter: EventEmitterLike<FolderStateChangeEvent>;
	private readonly clientsChangedEmitter: EventEmitterLike<void>;
	private lifecycleQueue: Promise<void> = Promise.resolve();
	private binaryPrompted = false;

	public readonly onDidStateChange: EventSubscribe<FolderStateChangeEvent>;
	public readonly onDidClientsChange: EventSubscribe<void>;
	protected readonly host: ClientHostAdapter<TFolder>;
	private readonly extensionVersion: string;

	public constructor(host: ClientHostAdapter<TFolder>, extensionVersion: string) {
		this.host = host;
		this.extensionVersion = extensionVersion;
		this.outputChannel = host.createOutputChannel();
		this.stateChangeEmitter = host.createEventEmitter<FolderStateChangeEvent>();
		this.clientsChangedEmitter = host.createEventEmitter<void>();
		this.onDidStateChange = this.stateChangeEmitter.event;
		this.onDidClientsChange = this.clientsChangedEmitter.event;
	}

	public get folders(): Array<TFolder> {
		return [...this.entries.values()].map((entry) => entry.folder);
	}

	public binaryInfoFor(folderUri: string | null): ResolvedBinary | null {
		if (folderUri !== null && folderUri.length > 0) {
			const specific = this.resolvedBinaries.get(folderUri);
			if (specific !== undefined) {
				return specific;
			}
		}
		return this.resolvedBinaries.values().next().value ?? null;
	}

	public folderForUriString(uriString: string): TFolder | undefined {
		const workspaceFolder = this.host.getWorkspaceFolderForUri(uriString);
		if (workspaceFolder !== undefined && this.entries.has(workspaceFolder.uri.toString())) {
			return workspaceFolder;
		}
		return this.entries.values().next().value?.folder;
	}

	public activeFolderUri(): string | null {
		const editorUri = this.host.getActiveEditorUri();
		if (editorUri !== null) {
			const folder = this.folderForUriString(editorUri);
			if (folder !== undefined) {
				return folder.uri.toString();
			}
		}
		return this.entries.keys().next().value ?? null;
	}

	private enqueueLifecycle(op: () => Promise<void>): Promise<void> {
		const next = this.lifecycleQueue.then(op, op);
		this.lifecycleQueue = next.catch(() => {});
		return next;
	}

	public syncWorkspaceFolders(): Promise<void> {
		return this.enqueueLifecycle(() => this.syncWorkspaceFoldersLocked());
	}

	private async syncWorkspaceFoldersLocked(): Promise<void> {
		const currentFolders = this.host.getWorkspaceFolders();
		const wanted = new Map<string, TFolder>();
		for (const folder of currentFolders) {
			if (folder.uri.scheme !== 'file') {
				continue;
			}
			const settings = this.host.readSettings(folder);
			if (this.host.shouldActivateFolder(folder.uri.fsPath, settings)) {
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

	public restartAll(): Promise<void> {
		return this.enqueueLifecycle(async () => {
			this.resolvedBinaries.clear();
			this.binaryPrompted = false;
			for (const key of Array.from(this.entries.keys())) {
				await this.stopFolder(key);
			}
			await this.syncWorkspaceFoldersLocked();
		});
	}

	public invalidateAll(): void {
		for (const entry of this.entries.values()) {
			entry.duplicatesGeneration += 1;
			entry.duplicatesCache.clear();
			entry.duplicatesInFlight.clear();
			entry.architectureGeneration += 1;
			entry.architectureCache = null;
			entry.architectureInFlight = null;
			entry.trustGeneration += 1;
			entry.trustCache = null;
			entry.trustInFlight = null;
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
		if (entry === undefined) {
			return null;
		}
		const groupBy = options.groupBy ?? 'roi';
		const isCacheable = options.minTokens === undefined;
		if (options.force !== true && isCacheable) {
			const cached = entry.duplicatesCache.get(groupBy);
			if (cached !== undefined) {
				return cached;
			}
			const pending = entry.duplicatesInFlight.get(groupBy);
			if (pending !== undefined) {
				return pending;
			}
		}
		const generation = entry.duplicatesGeneration;
		const request = entry.client
			.sendRequest(METHOD_WORKSPACE_DUPLICATES, {
				groupBy,
				...(options.minTokens !== undefined ? { minTokens: options.minTokens } : null),
			})
			.then((raw) => {
				const parsed = parseWorkspaceDuplicates(raw);
				if (isCacheable && entry.duplicatesGeneration === generation) {
					entry.duplicatesCache.set(groupBy, parsed);
				}
				return parsed;
			});
		if (isCacheable) {
			entry.duplicatesInFlight.set(groupBy, request);
			const clearInFlight = (): void => {
				if (entry.duplicatesInFlight.get(groupBy) === request) {
					entry.duplicatesInFlight.delete(groupBy);
				}
			};
			void request.then(clearInFlight, clearInFlight);
		}
		return request;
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
		if (entry === undefined) {
			return null;
		}
		const raw = await entry.client.sendRequest(METHOD_CLUSTER_COMPARE, params);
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
		if (entry === undefined) {
			return null;
		}
		const isDefaultQuery =
			params.dsmDepth === undefined &&
			params.focus === undefined &&
			params.cyclesOnly === undefined;
		if (params.force !== true && isDefaultQuery) {
			if (entry.architectureCache !== null) {
				return entry.architectureCache;
			}
			if (entry.architectureInFlight !== null) {
				return entry.architectureInFlight;
			}
		}
		const generation = entry.architectureGeneration;
		const request = entry.client
			.sendRequest(METHOD_ARCHITECTURE_OVERVIEW, {
				...(params.dsmDepth !== undefined ? { dsmDepth: params.dsmDepth } : null),
				...(params.focus !== undefined ? { focus: params.focus } : null),
				...(params.cyclesOnly !== undefined ? { cyclesOnly: params.cyclesOnly } : null),
			})
			.then((raw) => {
				const parsed = parseArchitectureOverview(raw);
				if (isDefaultQuery && entry.architectureGeneration === generation) {
					entry.architectureCache = parsed;
				}
				return parsed;
			});
		if (isDefaultQuery) {
			entry.architectureInFlight = request;
			const clearInFlight = (): void => {
				if (entry.architectureInFlight === request) {
					entry.architectureInFlight = null;
				}
			};
			void request.then(clearInFlight, clearInFlight);
		}
		return request;
	}

	public async getTrustStatus(
		folderUri: string,
		force = false,
	): Promise<TrustStatusResponse | null> {
		const entry = this.entries.get(folderUri);
		if (entry === undefined) {
			return null;
		}
		if (!force) {
			if (entry.trustCache !== null) {
				return entry.trustCache;
			}
			if (entry.trustInFlight !== null) {
				return entry.trustInFlight;
			}
		}
		const generation = entry.trustGeneration;
		const request = entry.client.sendRequest(METHOD_TRUST_STATUS, {}).then((raw) => {
			const parsed = parseTrustStatus(raw);
			if (entry.trustGeneration === generation) {
				entry.trustCache = parsed;
			}
			return parsed;
		});
		entry.trustInFlight = request;
		const clearInFlight = (): void => {
			if (entry.trustInFlight === request) {
				entry.trustInFlight = null;
			}
		};
		void request.then(clearInFlight, clearInFlight);
		return request;
	}

	private async ensureBinary(folder: TFolder): Promise<ResolvedBinary | null> {
		const folderKey = folder.uri.toString();
		const cached = this.resolvedBinaries.get(folderKey);
		if (cached !== undefined) {
			return cached;
		}
		const settings = this.host.readSettings(folder);
		try {
			const resolved = await this.host.resolveBinary({
				configuredPath: settings.path,
				workspaceDir: folder.uri.fsPath,
				globalStorageDir: this.host.globalStoragePath,
				extensionVersion: this.extensionVersion,
				autoDownload: settings.autoDownload,
				confirmDownload: async (tag, targetDir) => {
					const choice = await this.host.confirmDownload(tag, targetDir);
					if (choice === 'locate') {
						this.binaryPrompted = true;
						void this.host.promptLocateBinary().catch((error: unknown) => {
							const msg = error instanceof Error ? error.message : String(error);
							this.outputChannel.appendLine(`[kiban] locate-binary prompt failed: ${msg}`);
						});
						return false;
					}
					return choice === 'download';
				},
			});
			if (resolved !== null) {
				this.resolvedBinaries.set(folderKey, resolved);
				this.outputChannel.appendLine(
					`[kiban] using binary ${resolved.executablePath} for ${folder.name} (source: ${resolved.source})`,
				);
				return resolved;
			}
		} catch (error) {
			const msg = error instanceof Error ? error.message : String(error);
			this.outputChannel.appendLine(`[kiban] binary resolution failed: ${msg}`);
			this.host.showErrorMessage(`Kiban failed to locate binary: ${msg}`);
			return null;
		}

		if (!this.binaryPrompted) {
			this.binaryPrompted = true;
			void this.host.promptMissingBinary().catch((error: unknown) => {
				const msg = error instanceof Error ? error.message : String(error);
				this.outputChannel.appendLine(`[kiban] missing-binary prompt failed: ${msg}`);
			});
		}
		return null;
	}

	private async startFolder(folder: TFolder): Promise<void> {
		const binary = await this.ensureBinary(folder);
		if (binary === null) {
			return;
		}
		const settings = this.host.readSettings(folder);
		const args = ['lsp', '--dir', folder.uri.fsPath];
		if (settings.externalBridge === 'off') {
			args.push('--no-lsp');
		}
		const configWatcher = this.host.createConfigWatcher(folder);
		const client = this.host.createLanguageClient({
			folder,
			binaryPath: binary.executablePath,
			args,
			configWatcher,
			outputChannel: this.outputChannel,
		});
		const folderKey = folder.uri.toString();
		const entry: FolderClientEntry<TFolder> = {
			folder,
			client,
			configWatcher,
			duplicatesGeneration: 0,
			duplicatesCache: new Map(),
			duplicatesInFlight: new Map(),
			architectureGeneration: 0,
			architectureCache: null,
			architectureInFlight: null,
			trustGeneration: 0,
			trustCache: null,
			trustInFlight: null,
		};

		try {
			await client.setTrace(settings.traceServer);
			await client.start();
		} catch (error) {
			configWatcher.dispose();
			const msg = error instanceof Error ? error.message : String(error);
			this.outputChannel.appendLine(`[kiban] failed to start ${folder.name}: ${msg}`);
			this.host.showErrorMessage(`Kiban failed to start for ${folder.name}: ${msg}`);
			return;
		}

		this.entries.set(folderKey, entry);
		client.onNotification(METHOD_WORKSPACE_STATE_CHANGED, (raw: unknown) => {
			try {
				const change = parseWorkspaceStateChanged(raw);
				switch (change.kind) {
					case 'duplicates':
						entry.duplicatesGeneration += 1;
						entry.duplicatesCache.clear();
						entry.duplicatesInFlight.clear();
						break;
					case 'architecture':
						entry.architectureGeneration += 1;
						entry.architectureCache = null;
						entry.architectureInFlight = null;
						break;
					case 'trust':
						entry.trustGeneration += 1;
						entry.trustCache = null;
						entry.trustInFlight = null;
						break;
				}
				this.stateChangeEmitter.fire({ folderUri: folderKey, change });
			} catch (error) {
				const msg = error instanceof Error ? error.message : String(error);
				this.outputChannel.appendLine(`[kiban] ignored malformed state event: ${msg}`);
			}
		});
	}

	private async stopFolder(folderKey: string): Promise<void> {
		const entry = this.entries.get(folderKey);
		this.resolvedBinaries.delete(folderKey);
		if (entry === undefined) {
			return;
		}
		this.entries.delete(folderKey);
		entry.configWatcher.dispose();
		try {
			await entry.client.stop();
		} catch (error) {
			const msg = error instanceof Error ? error.message : String(error);
			this.outputChannel.appendLine(`[kiban] error stopping client ${folderKey}: ${msg}`);
		}
	}

	public stopAll(): Promise<void> {
		return this.enqueueLifecycle(async () => {
			for (const key of Array.from(this.entries.keys())) {
				await this.stopFolder(key);
			}
		});
	}

	public dispose(): void {
		void this.stopAll();
		this.stateChangeEmitter.dispose();
		this.clientsChangedEmitter.dispose();
		this.outputChannel.dispose();
	}
}
