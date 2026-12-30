import type { BinaryResolveOptions, ResolvedBinary } from '@/binary';
import { WorkspaceClientManagerCore } from '@/clientManagerCore';
import type {
	ClientHostAdapter,
	CreateLanguageClientParams,
	DisposableLike,
	EventEmitterLike,
	LspClientLike,
	WorkspaceFolderLike,
} from '@/clientManagerCore';
import { KibanSettingsSchema } from '@/config';
import type { KibanSettings } from '@/config';
import {
	METHOD_ARCHITECTURE_OVERVIEW,
	METHOD_TRUST_STATUS,
	METHOD_WORKSPACE_DUPLICATES,
} from '@/protocol';
import type {
	ArchitectureOverviewResponse,
	TrustStatusResponse,
	WorkspaceDuplicatesResponse,
} from '@/protocol';

export interface FakeFolder extends WorkspaceFolderLike {
	readonly uri: {
		readonly scheme: string;
		readonly fsPath: string;
		toString(): string;
	};
}

export function makeFolder(
	index: number,
	name: string,
	fsPath: string,
	scheme = 'file',
): FakeFolder {
	const uriString = scheme === 'file' ? `file://${fsPath}` : `${scheme}://${fsPath}`;
	return {
		index,
		name,
		uri: {
			scheme,
			fsPath,
			toString: () => uriString,
		},
	};
}

function createFakeEmitter<T>(): EventEmitterLike<T> & { disposed: boolean } {
	const listeners = new Set<(event: T) => void>();
	const emitter: EventEmitterLike<T> & { disposed: boolean } = {
		disposed: false,
		event: (listener) => {
			listeners.add(listener);
			return {
				dispose: () => {
					listeners.delete(listener);
				},
			};
		},
		fire: (data) => {
			for (const listener of listeners) {
				listener(data);
			}
		},
		dispose: () => {
			emitter.disposed = true;
			listeners.clear();
		},
	};
	return emitter;
}

export interface FakeClientRecord {
	readonly folder: FakeFolder;
	readonly binaryPath: string;
	readonly args: ReadonlyArray<string>;
	readonly traces: Array<KibanSettings['traceServer']>;
	readonly requests: Array<{ method: string; params: unknown }>;
	readonly notificationHandlers: Map<string, (params: unknown) => void>;
	started: boolean;
	stopped: boolean;
	emitNotification(method: string, payload: unknown): void;
}

export function makeDuplicatesPayload(tag: string): WorkspaceDuplicatesResponse {
	return {
		warmed: true,
		totalSites: 2,
		estimatedSavingsLines: 8,
		clusters: [
			{
				fingerprint: `rust:${tag}`,
				tier: 2,
				similarityPercent: 95,
				maxTokens: 32,
				maxLines: 8,
				estimatedSavingsLines: 8,
				sites: [],
			},
		],
	};
}

export function makeArchitecturePayload(score: number): ArchitectureOverviewResponse {
	return {
		warmed: true,
		healthScore: score,
		healthPillars: [],
		layers: [],
		cycles: [],
		drift: [],
		reachability: [],
		dsm: {
			labels: [],
			cycle_blocks: [],
			cells: [],
			total_edges: 0,
			cellEdges: [],
			html: '',
		},
		hotspots: [],
		collisions: [],
	};
}

function makeTrustPayload(trusted: boolean): TrustStatusResponse {
	return {
		trusted,
		pendingCallbacks: trusted ? [] : ['custom/check'],
		pendingDynamicGrammars: [],
		trustCommand: 'kiban trust',
	};
}

export interface TestHarness {
	manager: WorkspaceClientManagerCore<FakeFolder>;
	folders: Array<FakeFolder>;
	activeEditorUri: string | null;
	settingsByFolder: Map<string, KibanSettings>;
	activatedPaths: Set<string>;
	clients: Array<FakeClientRecord>;
	watchers: Array<{ folderUri: string; disposed: boolean }>;
	logs: Array<string>;
	errors: Array<string>;
	resolveCalls: Array<BinaryResolveOptions>;
	failStartFor: Set<string>;
	failStopFor: Set<string>;
	requestHandlers: Map<string, (method: string, params: unknown) => Promise<object | null>>;
	outputDisposed: () => boolean;
}

export function createHarness(): TestHarness {
	const folders: Array<FakeFolder> = [];
	const settingsByFolder = new Map<string, KibanSettings>();
	const activatedPaths = new Set<string>();
	const clients: Array<FakeClientRecord> = [];
	const watchers: Array<{ folderUri: string; disposed: boolean }> = [];
	const logs: Array<string> = [];
	const errors: Array<string> = [];
	const resolveCalls: Array<BinaryResolveOptions> = [];
	const failStartFor = new Set<string>();
	const failStopFor = new Set<string>();
	const requestHandlers = new Map<
		string,
		(method: string, params: unknown) => Promise<object | null>
	>();
	let outputDisposedFlag = false;
	const state: { activeEditorUri: string | null } = { activeEditorUri: null };

	const host: ClientHostAdapter<FakeFolder> = {
		globalStoragePath: '/tmp/acme-storage',
		getWorkspaceFolders: () => folders,
		getWorkspaceFolderForUri: (uriString) =>
			folders.find(
				(f) => uriString.startsWith(`${f.uri.toString()}/`) || uriString === f.uri.toString(),
			),
		getActiveEditorUri: () => state.activeEditorUri,
		readSettings: (folder) => {
			if (folder !== undefined) {
				const found = settingsByFolder.get(folder.uri.toString());
				if (found !== undefined) {
					return found;
				}
			}
			return KibanSettingsSchema.parse({});
		},
		shouldActivateFolder: (folderPath, settings) => {
			if (!settings.enable) {
				return false;
			}
			return settings.enableWithoutConfig || activatedPaths.has(folderPath);
		},
		resolveBinary: async (options) => {
			resolveCalls.push(options);
			const configured = options.configuredPath.trim();
			const result: ResolvedBinary = {
				executablePath: configured.length > 0 ? configured : '/opt/bin/kiban',
				source: configured.length > 0 ? 'setting' : 'path',
			};
			return result;
		},
		createOutputChannel: () => ({
			appendLine: (line) => {
				logs.push(line);
			},
			dispose: () => {
				outputDisposedFlag = true;
			},
		}),
		createEventEmitter: <T>() => createFakeEmitter<T>(),
		createConfigWatcher: (folder): DisposableLike => {
			const record = { folderUri: folder.uri.toString(), disposed: false };
			watchers.push(record);
			return {
				dispose: () => {
					record.disposed = true;
				},
			};
		},
		createLanguageClient: (params: CreateLanguageClientParams<FakeFolder>): LspClientLike => {
			const folderKey = params.folder.uri.toString();
			const notificationHandlers = new Map<string, (payload: unknown) => void>();
			const record: FakeClientRecord = {
				folder: params.folder,
				binaryPath: params.binaryPath,
				args: [...params.args],
				traces: [],
				requests: [],
				notificationHandlers,
				started: false,
				stopped: false,
				emitNotification: (method, payload) => {
					notificationHandlers.get(method)?.(payload);
				},
			};
			clients.push(record);

			return {
				setTrace: async (mode) => {
					record.traces.push(mode);
				},
				start: async () => {
					if (failStartFor.has(folderKey)) {
						throw new Error(`boom starting ${params.folder.name}`);
					}
					record.started = true;
				},
				stop: async () => {
					record.stopped = true;
					if (failStopFor.has(folderKey)) {
						throw new Error(`boom stopping ${params.folder.name}`);
					}
				},
				sendRequest: async (method: string, reqParams: unknown): Promise<object | null> => {
					record.requests.push({ method, params: reqParams });
					const custom = requestHandlers.get(folderKey);
					if (custom !== undefined) {
						return custom(method, reqParams);
					}
					if (method === METHOD_WORKSPACE_DUPLICATES) {
						return makeDuplicatesPayload(params.folder.name);
					}
					if (method === METHOD_ARCHITECTURE_OVERVIEW) {
						return makeArchitecturePayload(params.folder.index === 0 ? 91 : 77);
					}
					if (method === METHOD_TRUST_STATUS) {
						return makeTrustPayload(params.folder.index === 0);
					}
					return null;
				},
				onNotification: (method, handler) => {
					notificationHandlers.set(method, handler);
				},
			};
		},
		confirmDownload: async () => 'cancel',
		promptMissingBinary: async () => {},
		promptLocateBinary: async () => {},
		showErrorMessage: (message) => {
			errors.push(message);
		},
	};

	const manager = new WorkspaceClientManagerCore(host, '0.1.0-rc.11');
	return {
		manager,
		folders,
		get activeEditorUri() {
			return state.activeEditorUri;
		},
		set activeEditorUri(val: string | null) {
			state.activeEditorUri = val;
		},
		settingsByFolder,
		activatedPaths,
		clients,
		watchers,
		logs,
		errors,
		resolveCalls,
		failStartFor,
		failStopFor,
		requestHandlers,
		outputDisposed: () => outputDisposedFlag,
	};
}
