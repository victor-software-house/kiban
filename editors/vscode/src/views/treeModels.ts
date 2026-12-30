import { basename } from 'node:path';
import { resolveCycleBreakerTarget } from '@/cycleBreaker';
import type { CycleBreakerTarget } from '@/cycleBreaker';
import type {
	ArchFinding,
	ArchitectureOverviewResponse,
	CloneClusterView,
	CloneSiteView,
	CycleEdge,
	CycleView,
	DsmCellEdges,
	HotspotEntry,
	PillarScore,
	SymbolClash,
	TrustStatusResponse,
	WorkspaceDuplicatesResponse,
} from '@/protocol';

export interface FolderSummaryInput {
	folderUri: string;
	folderName: string;
}

export type DuplicateTreeNode =
	| {
			tag: 'folder';
			folderUri: string;
			folderName: string;
			clusterCount: number;
			savingsLines: number;
			warmed: boolean;
			clusters: ReadonlyArray<CloneClusterView>;
	  }
	| {
			tag: 'cluster';
			folderUri: string;
			cluster: CloneClusterView;
	  }
	| {
			tag: 'site';
			folderUri: string;
			cluster: CloneClusterView;
			site: CloneSiteView;
			siteIndex: number;
	  }
	| {
			tag: 'empty';
			message: string;
	  };

export type ArchSectionKind = 'layers' | 'cycles' | 'drift' | 'reachability';

export type ArchTreeNode =
	| {
			tag: 'folder';
			folderUri: string;
			folderName: string;
			overview: ArchitectureOverviewResponse;
	  }
	| {
			tag: 'health';
			score: number;
			pillars: ReadonlyArray<PillarScore>;
	  }
	| {
			tag: 'pillar';
			pillar: PillarScore;
	  }
	| {
			tag: 'section';
			folderUri: string;
			section: ArchSectionKind;
			label: string;
			count: number;
			findings: ReadonlyArray<ArchFinding>;
			cycles: ReadonlyArray<CycleView>;
			dsmCellEdges: ReadonlyArray<DsmCellEdges>;
	  }
	| {
			tag: 'finding';
			finding: ArchFinding;
	  }
	| {
			tag: 'cycle';
			folderUri: string;
			index: number;
			cycle: CycleView;
			dsmCellEdges: ReadonlyArray<DsmCellEdges>;
	  }
	| {
			tag: 'cycleMember';
			path: string;
			uri: string;
	  }
	| {
			tag: 'cycleBreaker';
			folderUri: string;
			edge: CycleEdge;
			target: CycleBreakerTarget;
	  }
	| {
			tag: 'empty';
			message: string;
	  };

export type HotspotSectionKind = 'hotspots' | 'collisions';

export type HotspotTreeNode =
	| {
			tag: 'folder';
			folderUri: string;
			folderName: string;
			overview: ArchitectureOverviewResponse;
	  }
	| {
			tag: 'section';
			folderUri: string;
			section: HotspotSectionKind;
			label: string;
			hotspots: ReadonlyArray<HotspotEntry>;
			collisions: ReadonlyArray<SymbolClash>;
	  }
	| {
			tag: 'hotspot';
			folderUri: string;
			entry: HotspotEntry;
	  }
	| {
			tag: 'collision';
			folderUri: string;
			clash: SymbolClash;
	  }
	| {
			tag: 'empty';
			message: string;
	  };

export interface StatusBarPresentation {
	text: string;
	tooltip: string;
	tone: 'normal' | 'warning' | 'error';
}

/** Formats a cluster header label for the Duplicates TreeView. */
export function formatClusterLabel(cluster: CloneClusterView): string {
	const firstSymbol = cluster.sites.find(
		(site) => site.symbol !== undefined && site.symbol.length > 0,
	)?.symbol;
	const lead = firstSymbol ?? basename(cluster.sites[0]?.path ?? cluster.fingerprint);
	return `T${cluster.tier} · ${cluster.similarityPercent}% · ${lead}`;
}

/** Formats secondary metadata for a cluster item. */
export function formatClusterDescription(cluster: CloneClusterView): string {
	return `${cluster.sites.length} sites · ~${cluster.estimatedSavingsLines} lines saved`;
}

/** Formats a single clone site row. */
export function formatSiteLabel(site: CloneSiteView): string {
	const loc = `${site.path}:${site.line}`;
	return site.symbol !== undefined && site.symbol.length > 0 ? `${loc} (${site.symbol})` : loc;
}

/** Builds root nodes for the Duplicates TreeView across one or more folders. */
export function buildDuplicateRootNodes(
	folders: ReadonlyArray<FolderSummaryInput & { data: WorkspaceDuplicatesResponse | null }>,
): Array<DuplicateTreeNode> {
	if (folders.length === 0) {
		return [{ tag: 'empty', message: 'No active Kiban workspace folders.' }];
	}
	if (folders.length === 1) {
		const single = folders[0];
		if (!single?.data) {
			return [{ tag: 'empty', message: 'Indexing workspace duplicates...' }];
		}
		if (!single.data.warmed && single.data.clusters.length === 0) {
			return [{ tag: 'empty', message: 'Warming workspace index...' }];
		}
		if (single.data.clusters.length === 0) {
			return [{ tag: 'empty', message: 'No duplicate clusters found.' }];
		}
		return single.data.clusters.map((cluster) => ({
			tag: 'cluster',
			folderUri: single.folderUri,
			cluster,
		}));
	}
	return folders.map((item) => ({
		tag: 'folder',
		folderUri: item.folderUri,
		folderName: item.folderName,
		clusterCount: item.data?.clusters.length ?? 0,
		savingsLines: item.data?.estimatedSavingsLines ?? 0,
		warmed: item.data?.warmed ?? false,
		clusters: item.data?.clusters ?? [],
	}));
}

/** Builds child nodes for a cluster or folder node in the Duplicates TreeView. */
export function buildDuplicateChildNodes(node: DuplicateTreeNode): Array<DuplicateTreeNode> {
	switch (node.tag) {
		case 'folder':
			if (node.clusters.length === 0) {
				return [
					{
						tag: 'empty',
						message: node.warmed ? 'No duplicate clusters found.' : 'Warming workspace index...',
					},
				];
			}
			return node.clusters.map((cluster) => ({
				tag: 'cluster',
				folderUri: node.folderUri,
				cluster,
			}));
		case 'cluster':
			return node.cluster.sites.map((site, siteIndex) => ({
				tag: 'site',
				folderUri: node.folderUri,
				cluster: node.cluster,
				site,
				siteIndex,
			}));
		case 'site':
		case 'empty':
			return [];
	}
}

function buildArchSections(
	folderUri: string,
	overview: ArchitectureOverviewResponse,
): Array<ArchTreeNode> {
	return [
		{
			tag: 'health',
			score: overview.healthScore,
			pillars: overview.healthPillars,
		},
		{
			tag: 'section',
			folderUri,
			section: 'layers',
			label: 'Layer & Boundary Rules',
			count: overview.layers.length,
			findings: overview.layers,
			cycles: [],
			dsmCellEdges: [],
		},
		{
			tag: 'section',
			folderUri,
			section: 'cycles',
			label: 'Module Cycles',
			count: overview.cycles.length,
			findings: [],
			cycles: overview.cycles,
			dsmCellEdges: overview.dsm.cellEdges,
		},
		{
			tag: 'section',
			folderUri,
			section: 'drift',
			label: 'Intent Drift',
			count: overview.drift.length,
			findings: overview.drift,
			cycles: [],
			dsmCellEdges: [],
		},
		{
			tag: 'section',
			folderUri,
			section: 'reachability',
			label: 'Reachability',
			count: overview.reachability.length,
			findings: overview.reachability,
			cycles: [],
			dsmCellEdges: [],
		},
	];
}

/** Builds root nodes for the Architecture & Drift TreeView. */
export function buildArchRootNodes(
	folders: ReadonlyArray<FolderSummaryInput & { overview: ArchitectureOverviewResponse | null }>,
): Array<ArchTreeNode> {
	if (folders.length === 0) {
		return [{ tag: 'empty', message: 'No active Kiban workspace folders.' }];
	}
	if (folders.length === 1) {
		const single = folders[0];
		if (single === undefined || single.overview === null) {
			return [{ tag: 'empty', message: 'Loading architecture overview...' }];
		}
		return buildArchSections(single.folderUri, single.overview);
	}
	const out: Array<ArchTreeNode> = [];
	for (const item of folders) {
		if (item.overview !== null) {
			out.push({
				tag: 'folder',
				folderUri: item.folderUri,
				folderName: item.folderName,
				overview: item.overview,
			});
		}
	}
	return out.length > 0 ? out : [{ tag: 'empty', message: 'Loading architecture overview...' }];
}

/** Builds children for one node in the Architecture & Drift TreeView. */
export function buildArchChildNodes(node: ArchTreeNode): Array<ArchTreeNode> {
	switch (node.tag) {
		case 'folder':
			return buildArchSections(node.folderUri, node.overview);
		case 'health':
			return node.pillars.map((pillar) => ({ tag: 'pillar', pillar }));
		case 'section':
			if (node.section === 'cycles') {
				if (node.cycles.length === 0) {
					return [{ tag: 'empty', message: 'No module cycles detected.' }];
				}
				return node.cycles.map((cycle, index) => ({
					tag: 'cycle',
					folderUri: node.folderUri,
					index,
					cycle,
					dsmCellEdges: node.dsmCellEdges,
				}));
			}
			if (node.findings.length === 0) {
				return [{ tag: 'empty', message: `No ${node.label.toLowerCase()} findings.` }];
			}
			return node.findings.map((finding) => ({ tag: 'finding', finding }));
		case 'cycle': {
			const children: Array<ArchTreeNode> = [];
			for (let i = 0; i < node.cycle.members.length; i += 1) {
				const member = node.cycle.members[i];
				const uri = node.cycle.memberUris[i];
				if (member !== undefined && uri !== undefined) {
					children.push({ tag: 'cycleMember', path: member, uri });
				}
			}
			for (const edge of node.cycle.breakerEdges) {
				children.push({
					tag: 'cycleBreaker',
					folderUri: node.folderUri,
					edge,
					target: resolveCycleBreakerTarget(node.folderUri, edge, node.dsmCellEdges),
				});
			}
			return children;
		}
		case 'pillar':
		case 'finding':
		case 'cycleMember':
		case 'cycleBreaker':
		case 'empty':
			return [];
	}
}

function buildHotspotSections(
	folderUri: string,
	overview: ArchitectureOverviewResponse,
): Array<HotspotTreeNode> {
	return [
		{
			tag: 'section',
			folderUri,
			section: 'hotspots',
			label: 'Shared Utility Hotspots',
			hotspots: overview.hotspots,
			collisions: [],
		},
		{
			tag: 'section',
			folderUri,
			section: 'collisions',
			label: 'Cross-Module Collisions',
			hotspots: [],
			collisions: overview.collisions,
		},
	];
}

/** Builds root nodes for the Workspace Hotspots TreeView. */
export function buildHotspotRootNodes(
	folders: ReadonlyArray<FolderSummaryInput & { overview: ArchitectureOverviewResponse | null }>,
): Array<HotspotTreeNode> {
	if (folders.length === 0) {
		return [{ tag: 'empty', message: 'No active Kiban workspace folders.' }];
	}
	if (folders.length === 1) {
		const single = folders[0];
		if (!single?.overview) {
			return [{ tag: 'empty', message: 'Loading workspace hotspots...' }];
		}
		return buildHotspotSections(single.folderUri, single.overview);
	}
	const out: Array<HotspotTreeNode> = [];
	for (const item of folders) {
		if (item.overview) {
			out.push({
				tag: 'folder',
				folderUri: item.folderUri,
				folderName: item.folderName,
				overview: item.overview,
			});
		}
	}
	return out.length > 0 ? out : [{ tag: 'empty', message: 'Loading workspace hotspots...' }];
}

/** Builds child nodes for the Workspace Hotspots TreeView. */
export function buildHotspotChildNodes(node: HotspotTreeNode): Array<HotspotTreeNode> {
	switch (node.tag) {
		case 'folder':
			return buildHotspotSections(node.folderUri, node.overview);
		case 'section':
			if (node.section === 'hotspots') {
				if (node.hotspots.length === 0) {
					return [{ tag: 'empty', message: 'No shared utility hotspots indexed.' }];
				}
				return node.hotspots.map((entry) => ({
					tag: 'hotspot',
					folderUri: node.folderUri,
					entry,
				}));
			}
			if (node.collisions.length === 0) {
				return [{ tag: 'empty', message: 'No cross-module symbol collisions found.' }];
			}
			return node.collisions.map((clash) => ({
				tag: 'collision',
				folderUri: node.folderUri,
				clash,
			}));
		case 'hotspot':
		case 'collision':
		case 'empty':
			return [];
	}
}

/** Computes status bar text, tooltip, and severity tone from cached folder data. */
export function buildStatusBarPresentation(
	overview: ArchitectureOverviewResponse | null,
	trust: TrustStatusResponse | null,
	clusterCount: number,
): StatusBarPresentation {
	const untrusted =
		trust !== null &&
		!trust.trusted &&
		(trust.pendingCallbacks.length > 0 || trust.pendingDynamicGrammars.length > 0);
	const scoreLabel = overview ? String(Math.round(overview.healthScore)) : '…';
	const cycleCount = overview?.cycles.length ?? 0;
	const layerCount = overview?.layers.length ?? 0;

	const tooltipLines = [
		`Kiban health: ${overview ? overview.healthScore.toFixed(1) : 'indexing'} / 100`,
		`Duplicate clusters: ${clusterCount}`,
		`Layer/boundary findings: ${layerCount} · Cycles: ${cycleCount}`,
	];
	if (untrusted && trust !== null) {
		const pendingCount = trust.pendingCallbacks.length + trust.pendingDynamicGrammars.length;
		tooltipLines.push(
			`Untrusted workspace (${pendingCount} gated callbacks/grammars). Click to run \`${trust.trustCommand}\`.`,
		);
		return {
			text: `$(shield) kiban ${scoreLabel} (untrusted)`,
			tooltip: tooltipLines.join('\n'),
			tone: 'warning',
		};
	}
	if (cycleCount > 0 || layerCount > 0) {
		return {
			text: `$(layers) kiban ${scoreLabel}`,
			tooltip: tooltipLines.join('\n'),
			tone: 'warning',
		};
	}
	return {
		text: `$(layers) kiban ${scoreLabel}`,
		tooltip: tooltipLines.join('\n'),
		tone: 'normal',
	};
}
