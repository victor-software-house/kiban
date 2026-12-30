import { basename } from 'node:path';
import type { CloneClusterView, LspRange } from '@/protocol';

export interface DuplicateCodeLensSpec {
	range: LspRange;
	title: string;
	command: 'kiban.diff.compareCluster' | 'kiban.diff.previewExtract';
	fingerprint: string;
	siteIndex: number;
	peerIndex: number;
	siteUri: string;
}

/** Builds code lens entries for each clone site in `docUri`. */
export function buildCodeLensSpecsForDocument(
	docUri: string,
	clusters: ReadonlyArray<CloneClusterView>,
	normalizeUri: (uri: string) => string = (uri) => uri,
): Array<DuplicateCodeLensSpec> {
	const targetUri = normalizeUri(docUri);
	const specs: Array<DuplicateCodeLensSpec> = [];
	for (const cluster of clusters) {
		for (let idx = 0; idx < cluster.sites.length; idx += 1) {
			const site = cluster.sites[idx];
			if (!site || normalizeUri(site.uri) !== targetUri) {
				continue;
			}
			const peerIndex = idx === 0 ? 1 : 0;
			const peer = cluster.sites[peerIndex];
			if (!peer) {
				continue;
			}
			specs.push(
				{
					range: site.range,
					title: `Kiban: Duplicate (T${cluster.tier} · ${cluster.similarityPercent}% · ${cluster.sites.length} sites)`,
					command: 'kiban.diff.compareCluster',
					fingerprint: cluster.fingerprint,
					siteIndex: idx,
					peerIndex,
					siteUri: site.uri,
				},
				{
					range: site.range,
					title: `Compare with ${basename(peer.path)}:${peer.line}`,
					command: 'kiban.diff.compareCluster',
					fingerprint: cluster.fingerprint,
					siteIndex: idx,
					peerIndex,
					siteUri: site.uri,
				},
				{
					range: site.range,
					title: 'Extract helper',
					command: 'kiban.diff.previewExtract',
					fingerprint: cluster.fingerprint,
					siteIndex: idx,
					peerIndex,
					siteUri: site.uri,
				},
			);
		}
	}
	return specs;
}
