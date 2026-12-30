import { describe, expect, it } from 'bun:test';
import {
	createHarness,
	makeArchitecturePayload,
	makeDuplicatesPayload,
	makeFolder,
} from '@test/clientManagerFixtures';
import type { FolderStateChangeEvent } from '@/clientManagerCore';
import { KibanSettingsSchema } from '@/config';
import { METHOD_WORKSPACE_DUPLICATES, METHOD_WORKSPACE_STATE_CHANGED } from '@/protocol';
import type { WorkspaceDuplicatesResponse } from '@/protocol';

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
