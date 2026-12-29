import * as z from 'zod';

export const METHOD_WORKSPACE_DUPLICATES = 'kiban/workspaceDuplicates';
export const METHOD_CLUSTER_COMPARE = 'kiban/clusterCompare';
export const METHOD_ARCHITECTURE_OVERVIEW = 'kiban/architectureOverview';
export const METHOD_TRUST_STATUS = 'kiban/trustStatus';
export const METHOD_WORKSPACE_STATE_CHANGED = 'kiban/workspaceStateChanged';

export const DuplicateGroupBySchema = z.enum(['roi', 'tier', 'path']);
export type DuplicateGroupBy = z.infer<typeof DuplicateGroupBySchema>;

export const PositionSchema = z.object({
	line: z.int().nonnegative(),
	character: z.int().nonnegative(),
});
export type LspPosition = z.infer<typeof PositionSchema>;

export const RangeSchema = z.object({
	start: PositionSchema,
	end: PositionSchema,
});
export type LspRange = z.infer<typeof RangeSchema>;

export const CloneSiteViewSchema = z.object({
	path: z.string(),
	uri: z.string(),
	range: RangeSchema,
	line: z.int().nonnegative(),
	endLine: z.int().nonnegative(),
	tokens: z.int().nonnegative(),
	lines: z.int().nonnegative(),
	symbol: z.string().optional(),
	preview: z.string(),
});
export type CloneSiteView = z.infer<typeof CloneSiteViewSchema>;

export const CloneClusterViewSchema = z.object({
	fingerprint: z.string(),
	tier: z.int().min(1).max(3),
	similarityPercent: z.int().min(0).max(100),
	maxTokens: z.int().nonnegative(),
	maxLines: z.int().nonnegative(),
	estimatedSavingsLines: z.int().nonnegative(),
	sites: z.array(CloneSiteViewSchema),
});
export type CloneClusterView = z.infer<typeof CloneClusterViewSchema>;

export const WorkspaceDuplicatesResponseSchema = z.object({
	warmed: z.boolean(),
	clusters: z.array(CloneClusterViewSchema),
	totalSites: z.int().nonnegative(),
	estimatedSavingsLines: z.int().nonnegative(),
});
export type WorkspaceDuplicatesResponse = z.infer<typeof WorkspaceDuplicatesResponseSchema>;

export const CompareSideSchema = z.object({
	siteIndex: z.int().nonnegative(),
	path: z.string(),
	uri: z.string(),
	languageId: z.string(),
	content: z.string(),
	sliceStartLine: z.int().positive(),
	cloneStartLine: z.int().positive(),
	cloneEndLine: z.int().positive(),
	cloneRangeInSlice: RangeSchema,
	realRange: RangeSchema,
});
export type CompareSide = z.infer<typeof CompareSideSchema>;

export const HoleHighlightSchema = z.object({
	paramName: z.string(),
	leftRange: RangeSchema,
	rightRange: RangeSchema,
	leftText: z.string(),
	rightText: z.string(),
});
export type HoleHighlight = z.infer<typeof HoleHighlightSchema>;

export const GapHighlightSchema = z.object({
	side: z.enum(['left', 'right']),
	line: z.int().nonnegative(),
	reason: z.enum(['inserted', 'deleted']),
});
export type GapHighlight = z.infer<typeof GapHighlightSchema>;

export const ClusterCompareResponseSchema = z.object({
	fingerprint: z.string(),
	tier: z.int().min(1).max(3),
	siteCount: z.int().nonnegative(),
	left: CompareSideSchema,
	right: CompareSideSchema,
	holes: z.array(HoleHighlightSchema),
	gaps: z.array(GapHighlightSchema),
	extractApplicable: z.boolean(),
	extractSummary: z.string().optional(),
	notApplicableReason: z.string().optional(),
});
export type ClusterCompareResponse = z.infer<typeof ClusterCompareResponseSchema>;

export const SpanSchema = z.object({
	line: z.int().nonnegative(),
	column: z.int().nonnegative(),
	end_line: z.int().nonnegative(),
	end_column: z.int().nonnegative(),
	byte_start: z.int().nonnegative(),
	byte_end: z.int().nonnegative(),
});

export const RelatedLocationSchema = z.object({
	path: z.string(),
	span: SpanSchema,
	message: z.string(),
});

export const ArchFindingSchema = z.object({
	rule_id: z.string(),
	severity: z.string(),
	path: z.string(),
	span: SpanSchema,
	message: z.string(),
	note: z.string().nullable().optional(),
	related: z.array(RelatedLocationSchema).default([]),
	uri: z.string(),
	range: RangeSchema,
	relatedUris: z.array(z.string()).default([]),
});
export type ArchFinding = z.infer<typeof ArchFindingSchema>;

export const CycleEdgeSchema = z.object({
	fromPath: z.string(),
	fromUri: z.string(),
	toPath: z.string(),
	toUri: z.string(),
});
export type CycleEdge = z.infer<typeof CycleEdgeSchema>;

export const CycleViewSchema = z.object({
	members: z.array(z.string()),
	memberUris: z.array(z.string()),
	breakerEdges: z.array(CycleEdgeSchema),
});
export type CycleView = z.infer<typeof CycleViewSchema>;

export const ConcreteImportEdgeSchema = z.object({
	fromPath: z.string(),
	fromUri: z.string(),
	toPath: z.string(),
	toUri: z.string(),
	line: z.int().nonnegative(),
	rawSpecifier: z.string(),
	origin: z.enum(['direct', 'barrel']),
});
export type ConcreteImportEdge = z.infer<typeof ConcreteImportEdgeSchema>;

export const DsmCellEdgesSchema = z.object({
	row: z.int().nonnegative(),
	col: z.int().nonnegative(),
	fromGroup: z.string(),
	toGroup: z.string(),
	isCycle: z.boolean(),
	isViolation: z.boolean(),
	edges: z.array(ConcreteImportEdgeSchema),
});
export type DsmCellEdges = z.infer<typeof DsmCellEdgesSchema>;

export const DsmMatrixWithEdgesSchema = z.object({
	labels: z.array(z.string()),
	cycle_blocks: z.array(z.int().nonnegative().nullable()),
	cells: z.array(z.array(z.int().nonnegative())),
	total_edges: z.int().nonnegative(),
	cellEdges: z.array(DsmCellEdgesSchema),
	html: z.string(),
});
export type DsmMatrixWithEdges = z.infer<typeof DsmMatrixWithEdgesSchema>;

export const PillarScoreSchema = z.object({
	name: z.string(),
	raw_density: z.number(),
	shrunk_density: z.number(),
	score: z.number(),
	coverage_ratio: z.number(),
	weight: z.number(),
});
export type PillarScore = z.infer<typeof PillarScoreSchema>;

export const HotspotEntrySchema = z.object({
	path: z.string(),
	module: z.string(),
	name: z.string(),
	container: z.string().nullable().optional(),
	line: z.int().nonnegative(),
	signature: z.string(),
	callers: z.int().nonnegative(),
});
export type HotspotEntry = z.infer<typeof HotspotEntrySchema>;

export const SymbolClashSchema = z.object({
	left_path: z.string(),
	left_line: z.int().nonnegative(),
	left_name: z.string(),
	right_path: z.string(),
	right_line: z.int().nonnegative(),
	right_name: z.string(),
	score: z.number(),
	shared_stems: z.array(z.string()),
});
export type SymbolClash = z.infer<typeof SymbolClashSchema>;

export const ArchitectureOverviewResponseSchema = z.object({
	warmed: z.boolean(),
	healthScore: z.number(),
	healthPillars: z.array(PillarScoreSchema),
	layers: z.array(ArchFindingSchema),
	cycles: z.array(CycleViewSchema),
	drift: z.array(ArchFindingSchema),
	reachability: z.array(ArchFindingSchema),
	dsm: DsmMatrixWithEdgesSchema,
	hotspots: z.array(HotspotEntrySchema),
	collisions: z.array(SymbolClashSchema),
});
export type ArchitectureOverviewResponse = z.infer<typeof ArchitectureOverviewResponseSchema>;

export const TrustStatusResponseSchema = z.object({
	trusted: z.boolean(),
	pendingCallbacks: z.array(z.string()),
	pendingDynamicGrammars: z.array(z.string()),
	trustCommand: z.string(),
});
export type TrustStatusResponse = z.infer<typeof TrustStatusResponseSchema>;

export const WorkspaceStateChangedSchema = z.object({
	kind: z.enum(['duplicates', 'architecture', 'trust']),
	revision: z.int().nonnegative(),
});
export type WorkspaceStateChanged = z.infer<typeof WorkspaceStateChangedSchema>;

export function parseWorkspaceDuplicates(raw: unknown): WorkspaceDuplicatesResponse {
	return WorkspaceDuplicatesResponseSchema.parse(raw);
}

export function parseClusterCompare(raw: unknown): ClusterCompareResponse | null {
	if (raw === null || raw === undefined) {
		return null;
	}
	return ClusterCompareResponseSchema.parse(raw);
}

export function parseArchitectureOverview(raw: unknown): ArchitectureOverviewResponse {
	return ArchitectureOverviewResponseSchema.parse(raw);
}

export function parseTrustStatus(raw: unknown): TrustStatusResponse {
	return TrustStatusResponseSchema.parse(raw);
}

export function parseWorkspaceStateChanged(raw: unknown): WorkspaceStateChanged {
	return WorkspaceStateChangedSchema.parse(raw);
}
