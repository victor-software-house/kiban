import * as z from 'zod';
import { CycleEdgeSchema } from '@/protocol';
import type { ConcreteImportEdge, CycleEdge, DsmCellEdges } from '@/protocol';

export const CycleBreakerTargetSchema = z.object({
	folderUri: z.string().min(1),
	fromPath: z.string().min(1),
	fromUri: z.string().min(1),
	fromLine: z.int().positive().nullable(),
	toPath: z.string().min(1),
	toUri: z.string().min(1),
	rawSpecifier: z.string().nullable(),
	origin: z.enum(['direct', 'barrel']).nullable(),
});
export type CycleBreakerTarget = z.infer<typeof CycleBreakerTargetSchema>;

const CycleBreakerNodeArgSchema = z.object({
	tag: z.literal('cycleBreaker'),
	folderUri: z.string().min(1),
	edge: CycleEdgeSchema,
	target: CycleBreakerTargetSchema,
});

const CycleBreakerEdgeArgSchema = z.object({
	folderUri: z.string().min(1),
	edge: CycleEdgeSchema,
});

/** Finds the import line for a cycle edge in the matrix edges. */
export function resolveCycleBreakerTarget(
	folderUri: string,
	edge: CycleEdge,
	cellEdges: ReadonlyArray<DsmCellEdges>,
): CycleBreakerTarget {
	let best: ConcreteImportEdge | null = null;
	for (const cell of cellEdges) {
		for (const candidate of cell.edges) {
			const matchesUri = candidate.fromUri === edge.fromUri && candidate.toUri === edge.toUri;
			const matchesPath = candidate.fromPath === edge.fromPath && candidate.toPath === edge.toPath;
			if (!matchesUri && !matchesPath) {
				continue;
			}
			if (best === null) {
				best = candidate;
				continue;
			}
			const candidateIsDirect = candidate.origin === 'direct';
			const bestIsDirect = best.origin === 'direct';
			if (candidateIsDirect && !bestIsDirect) {
				best = candidate;
				continue;
			}
			if (candidateIsDirect === bestIsDirect && candidate.line < best.line) {
				best = candidate;
			}
		}
	}

	return {
		folderUri,
		fromPath: edge.fromPath,
		fromUri: edge.fromUri,
		fromLine: best !== null && best.line > 0 ? best.line : null,
		toPath: edge.toPath,
		toUri: edge.toUri,
		rawSpecifier: best !== null ? best.rawSpecifier : null,
		origin: best !== null ? best.origin : null,
	};
}

/** Reads a command input for opening a cycle edge side by side. */
export function parseCycleBreakerCommandArg(raw: unknown): CycleBreakerTarget | null {
	const nodeParsed = CycleBreakerNodeArgSchema.safeParse(raw);
	if (nodeParsed.success) {
		return nodeParsed.data.target;
	}
	const targetParsed = CycleBreakerTargetSchema.safeParse(raw);
	if (targetParsed.success) {
		return targetParsed.data;
	}
	const edgeParsed = CycleBreakerEdgeArgSchema.safeParse(raw);
	if (edgeParsed.success) {
		return {
			folderUri: edgeParsed.data.folderUri,
			fromPath: edgeParsed.data.edge.fromPath,
			fromUri: edgeParsed.data.edge.fromUri,
			fromLine: null,
			toPath: edgeParsed.data.edge.toPath,
			toUri: edgeParsed.data.edge.toUri,
			rawSpecifier: null,
			origin: null,
		};
	}
	return null;
}

/** Formats short line details for a cycle edge row. */
export function formatCycleBreakerDescription(target: CycleBreakerTarget): string | undefined {
	if (target.fromLine !== null && target.rawSpecifier !== null) {
		return `line ${target.fromLine} · "${target.rawSpecifier}"`;
	}
	if (target.fromLine !== null) {
		return `line ${target.fromLine}`;
	}
	return undefined;
}
