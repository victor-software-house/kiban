import { describe, expect, it } from 'bun:test';
import type { BinaryResolveOptions, ResolvedBinary } from '@/binary';
import { WorkspaceClientManagerCore } from '@/clientManagerCore';
import type {
	ClientHostAdapter,
	CreateLanguageClientParams,
	DisposableLike,
	EventEmitterLike,
	FolderStateChangeEvent,
	LspClientLike,
	WorkspaceFolderLike,
} from '@/clientManagerCore';
import { KibanSettingsSchema } from '@/config';
import type { KibanSettings } from '@/config';
import {
	METHOD_ARCHITECTURE_OVERVIEW,
	METHOD_TRUST_STATUS,
	METHOD_WORKSPACE_DUPLICATES,
	METHOD_WORKSPACE_STATE_CHANGED,
} from '@/protocol';
import type {
	ArchitectureOverviewResponse,
	TrustStatusResponse,
	WorkspaceDuplicatesResponse,
} from '@/protocol';

interface FakeFolder extends WorkspaceFolderLike {
	readonly uri: {
		readonly scheme: string;
		readonly fsPath: string;
		toString(): string;
	};
}

function makeFolder(index: number, name: string, fsPath: string, scheme = 'file'): FakeFolder {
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

interface FakeClientRecord {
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

function makeDuplicatesPayload(tag: string): WorkspaceDuplicatesResponse {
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

function makeArchitecturePayload(score: number): ArchitectureOverviewResponse {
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

interface TestHarness {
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

function createHarness(): TestHarness {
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

describe('WorkspaceClientManagerCore multi-root orchestration', () => {
	it('isolates clients, args, routing, caches, and state notifications across workspace roots', async () => {
		const h = createHarness();
		const alpha = makeFolder(0, 'alpha', '/ws/alpha');
		const beta = makeFolder(1, 'beta', '/ws/beta');
		const unconfigured = makeFolder(2, 'plain', '/ws/plain');
		const virtualFolder = makeFolder(3, 'scratch', '/virtual/scratch', 'untitled');

		h.folders.push(alpha, beta, unconfigured, virtualFolder);
		h.activatedPaths.add('/ws/alpha');
		h.activatedPaths.add('/ws/beta');
		h.settingsByFolder.set(
			alpha.uri.toString(),
			KibanSettingsSchema.parse({ traceServer: 'messages', externalBridge: 'auto' }),
		);
		h.settingsByFolder.set(
			beta.uri.toString(),
			KibanSettingsSchema.parse({ traceServer: 'verbose', externalBridge: 'off' }),
		);

		const stateEvents: Array<FolderStateChangeEvent> = [];
		let clientsChangedCount = 0;
		h.manager.onDidStateChange((ev) => stateEvents.push(ev));
		h.manager.onDidClientsChange(() => {
			clientsChangedCount += 1;
		});

		await h.manager.syncWorkspaceFolders();

		expect(h.manager.folders.map((f) => f.name)).toEqual(['alpha', 'beta']);
		expect(clientsChangedCount).toBe(1);
		expect(h.clients).toHaveLength(2);
		expect(h.clients[0]?.args).toEqual(['lsp', '--dir', '/ws/alpha']);
		expect(h.clients[0]?.traces).toEqual(['messages']);
		expect(h.clients[1]?.args).toEqual(['lsp', '--dir', '/ws/beta', '--no-lsp']);
		expect(h.clients[1]?.traces).toEqual(['verbose']);

		// Active editor routes to the matching root, falling back to first active folder.
		h.activeEditorUri = 'file:///ws/beta/src/mod.rs';
		expect(h.manager.activeFolderUri()).toBe(beta.uri.toString());
		h.activeEditorUri = 'file:///outside/other.rs';
		expect(h.manager.activeFolderUri()).toBe(alpha.uri.toString());

		// Populate caches for both roots.
		const alphaDups = await h.manager.getWorkspaceDuplicates(alpha.uri.toString());
		const betaDups = await h.manager.getWorkspaceDuplicates(beta.uri.toString());
		const alphaArch = await h.manager.getArchitectureOverview(alpha.uri.toString());
		const betaArch = await h.manager.getArchitectureOverview(beta.uri.toString());
		const alphaTrust = await h.manager.getTrustStatus(alpha.uri.toString());
		const betaTrust = await h.manager.getTrustStatus(beta.uri.toString());

		expect(alphaDups?.clusters[0]?.fingerprint).toBe('rust:alpha');
		expect(betaDups?.clusters[0]?.fingerprint).toBe('rust:beta');
		expect(alphaArch?.healthScore).toBe(91);
		expect(betaArch?.healthScore).toBe(77);
		expect(alphaTrust?.trusted).toBe(true);
		expect(betaTrust?.trusted).toBe(false);

		// A duplicates state change on alpha clears only alpha's duplicates cache.
		h.clients[0]?.emitNotification(METHOD_WORKSPACE_STATE_CHANGED, {
			kind: 'duplicates',
			revision: 1,
		});
		expect(stateEvents).toEqual([
			{ folderUri: alpha.uri.toString(), change: { kind: 'duplicates', revision: 1 } },
		]);
		expect(h.manager.getCachedDuplicates(alpha.uri.toString())).toBeNull();
		expect(h.manager.getCachedArchitecture(alpha.uri.toString())).not.toBeNull();
		expect(h.manager.getCachedTrust(alpha.uri.toString())).not.toBeNull();
		expect(h.manager.getCachedDuplicates(beta.uri.toString())).not.toBeNull();
	});

	it('adds and removes workspace folders incrementally without restarting unchanged roots', async () => {
		const h = createHarness();
		const alpha = makeFolder(0, 'alpha', '/ws/alpha');
		const beta = makeFolder(1, 'beta', '/ws/beta');
		const gamma = makeFolder(2, 'gamma', '/ws/gamma');

		h.folders.push(alpha, beta);
		h.activatedPaths.add('/ws/alpha');
		h.activatedPaths.add('/ws/beta');
		h.activatedPaths.add('/ws/gamma');

		await h.manager.syncWorkspaceFolders();
		expect(h.clients).toHaveLength(2);

		// Add gamma: only gamma starts; alpha and beta remain running.
		h.folders.push(gamma);
		await h.manager.syncWorkspaceFolders();
		expect(h.clients).toHaveLength(3);
		expect(h.clients[0]?.stopped).toBe(false);
		expect(h.clients[1]?.stopped).toBe(false);
		expect(h.clients[2]?.folder.name).toBe('gamma');
		expect(h.clients[2]?.started).toBe(true);

		// Remove alpha and disable beta: both stop and dispose watchers, gamma stays alive.
		h.folders.splice(0, 1);
		h.settingsByFolder.set(beta.uri.toString(), KibanSettingsSchema.parse({ enable: false }));
		await h.manager.syncWorkspaceFolders();

		expect(h.manager.folders.map((f) => f.name)).toEqual(['gamma']);
		expect(h.clients[0]?.stopped).toBe(true);
		expect(h.clients[1]?.stopped).toBe(true);
		expect(h.clients[2]?.stopped).toBe(false);
		expect(h.watchers.find((w) => w.folderUri === alpha.uri.toString())?.disposed).toBe(true);
		expect(h.watchers.find((w) => w.folderUri === beta.uri.toString())?.disposed).toBe(true);
		expect(h.watchers.find((w) => w.folderUri === gamma.uri.toString())?.disposed).toBe(false);
	});

	it('restarts all clients cleanly on configuration change and serializes lifecycle calls', async () => {
		const h = createHarness();
		const alpha = makeFolder(0, 'alpha', '/ws/alpha');
		const beta = makeFolder(1, 'beta', '/ws/beta');
		h.folders.push(alpha, beta);
		h.activatedPaths.add('/ws/alpha');
		h.activatedPaths.add('/ws/beta');

		await h.manager.syncWorkspaceFolders();
		expect(h.clients).toHaveLength(2);
		expect(h.resolveCalls).toHaveLength(2);

		// Change settings for alpha and trigger restartAll + concurrent sync.
		h.settingsByFolder.set(
			alpha.uri.toString(),
			KibanSettingsSchema.parse({
				path: '/custom/bin/kiban-v2',
				externalBridge: 'off',
				traceServer: 'verbose',
			}),
		);
		await Promise.all([h.manager.restartAll(), h.manager.syncWorkspaceFolders()]);

		// Old clients stopped and watchers disposed; new clients started with fresh settings.
		expect(h.clients).toHaveLength(4);
		expect(h.clients[0]?.stopped).toBe(true);
		expect(h.clients[1]?.stopped).toBe(true);
		expect(h.watchers[0]?.disposed).toBe(true);
		expect(h.watchers[1]?.disposed).toBe(true);

		const restartedAlpha = h.clients[2];
		expect(restartedAlpha?.folder.name).toBe('alpha');
		expect(restartedAlpha?.binaryPath).toBe('/custom/bin/kiban-v2');
		expect(restartedAlpha?.args).toEqual(['lsp', '--dir', '/ws/alpha', '--no-lsp']);
		expect(restartedAlpha?.traces).toEqual(['verbose']);
		expect(h.manager.binaryInfoFor(alpha.uri.toString())).toEqual({
			executablePath: '/custom/bin/kiban-v2',
			source: 'setting',
		});
	});

	it('deduplicates in-flight requests and prevents stale writes after invalidateAll', async () => {
		const h = createHarness();
		const alpha = makeFolder(0, 'alpha', '/ws/alpha');
		h.folders.push(alpha);
		h.activatedPaths.add('/ws/alpha');

		const deferred = Promise.withResolvers<WorkspaceDuplicatesResponse>();
		let callCount = 0;
		h.requestHandlers.set(alpha.uri.toString(), (method) => {
			if (method === METHOD_WORKSPACE_DUPLICATES) {
				callCount += 1;
				return deferred.promise;
			}
			return Promise.resolve(makeArchitecturePayload(90));
		});

		await h.manager.syncWorkspaceFolders();

		const reqA = h.manager.getWorkspaceDuplicates(alpha.uri.toString());
		const reqB = h.manager.getWorkspaceDuplicates(alpha.uri.toString());
		expect(callCount).toBe(1);

		// Invalidate while the request is still in flight; stale result must not populate cache.
		h.manager.invalidateAll();
		deferred.resolve(makeDuplicatesPayload('stale'));
		const [resA, resB] = await Promise.all([reqA, reqB]);
		expect(resA?.clusters[0]?.fingerprint).toBe('rust:stale');
		expect(resB?.clusters[0]?.fingerprint).toBe('rust:stale');
		expect(h.manager.getCachedDuplicates(alpha.uri.toString())).toBeNull();
	});

	it('handles start failures and disposes all resources even if stop throws', async () => {
		const h = createHarness();
		const broken = makeFolder(0, 'broken', '/ws/broken');
		const healthy = makeFolder(1, 'healthy', '/ws/healthy');
		h.folders.push(broken, healthy);
		h.activatedPaths.add('/ws/broken');
		h.activatedPaths.add('/ws/healthy');
		h.failStartFor.add(broken.uri.toString());
		h.failStopFor.add(healthy.uri.toString());

		await h.manager.syncWorkspaceFolders();

		// Broken folder cleaned up its watcher and was not added to active folders.
		expect(h.manager.folders.map((f) => f.name)).toEqual(['healthy']);
		expect(h.watchers.find((w) => w.folderUri === broken.uri.toString())?.disposed).toBe(true);
		expect(h.errors.some((msg) => msg.includes('broken'))).toBe(true);

		// Disposing stops remaining clients cleanly even when stop() throws.
		h.manager.dispose();
		await h.manager.stopAll();

		expect(h.manager.folders).toHaveLength(0);
		expect(h.watchers.every((w) => w.disposed)).toBe(true);
		expect(h.outputDisposed()).toBe(true);
		expect(h.logs.some((line) => line.includes('error stopping client'))).toBe(true);
	});
});
