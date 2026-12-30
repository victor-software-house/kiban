import * as vscode from 'vscode';
import type { WorkspaceClientManager } from '@/client';
import { parseCycleBreakerCommandArg, resolveCycleBreakerTarget } from '@/cycleBreaker';
import {
	appendKibanIgnorePaths,
	extractIgnorePathsForNode,
	parseDuplicateNodeArg,
	upsertDuplicateBaselineToml,
} from '@/suppressionEdits';

async function fileExists(uri: vscode.Uri): Promise<boolean> {
	try {
		await vscode.workspace.fs.stat(uri);
		return true;
	} catch {
		return false;
	}
}

async function applyWorkspaceTextEdit<TResult extends { content: string }>(
	fileUri: vscode.Uri,
	parentDirUri: vscode.Uri | null,
	transform: (existingText: string) => TResult,
	shouldWrite: (result: TResult) => boolean,
): Promise<TResult> {
	const exists = await fileExists(fileUri);
	if (exists) {
		const doc = await vscode.workspace.openTextDocument(fileUri);
		const existingText = doc.getText();
		const result = transform(existingText);
		if (!shouldWrite(result)) {
			return result;
		}
		const edit = new vscode.WorkspaceEdit();
		const fullRange = new vscode.Range(doc.positionAt(0), doc.positionAt(existingText.length));
		edit.replace(fileUri, fullRange, result.content);
		const applied = await vscode.workspace.applyEdit(edit);
		if (!applied || (doc.isDirty && !(await doc.save()))) {
			throw new Error(`Kiban could not write ${fileUri.fsPath}`);
		}
		return result;
	}

	const result = transform('');
	if (!shouldWrite(result)) {
		return result;
	}
	if (parentDirUri !== null) {
		await vscode.workspace.fs.createDirectory(parentDirUri);
	}
	const edit = new vscode.WorkspaceEdit();
	edit.createFile(fileUri, { ignoreIfExists: true });
	edit.insert(fileUri, new vscode.Position(0, 0), result.content);
	const applied = await vscode.workspace.applyEdit(edit);
	if (!applied) {
		throw new Error(`Kiban could not write ${fileUri.fsPath}`);
	}
	const openDoc =
		vscode.workspace.textDocuments.find((doc) => doc.uri.toString() === fileUri.toString()) ??
		(await vscode.workspace.openTextDocument(fileUri));
	if (openDoc.isDirty && !(await openDoc.save())) {
		throw new Error(`Kiban could not write ${fileUri.fsPath}`);
	}
	return result;
}

/** Saves a clone cap in `.kiban/baseline.toml` and reloads views. */
export async function baselineDuplicateCluster(rawArg: unknown): Promise<void> {
	const node = parseDuplicateNodeArg(rawArg);
	if (node === null) {
		void vscode.window.showInformationMessage('Select a duplicate cluster or site to baseline.');
		return;
	}
	const folderUri = vscode.Uri.parse(node.folderUri);
	const kibanDirUri = vscode.Uri.joinPath(folderUri, '.kiban');
	const baselineUri = vscode.Uri.joinPath(kibanDirUri, 'baseline.toml');
	const cap = Math.max(2, node.cluster.sites.length);

	const result = await applyWorkspaceTextEdit(
		baselineUri,
		kibanDirUri,
		(existing) => upsertDuplicateBaselineToml(existing, node.cluster.fingerprint, cap),
		(res) => res.changed,
	);
	if (!result.changed) {
		void vscode.window.showInformationMessage(
			`Cluster ${node.cluster.fingerprint} is already baselined at ${cap} sites.`,
		);
		return;
	}
	await vscode.commands.executeCommand('kiban.refresh');
	void vscode.window.showInformationMessage(
		`Baselined ${node.cluster.fingerprint} at ${cap} sites in .kiban/baseline.toml.`,
	);
}

/** Adds clone paths to `.kibanignore` and reloads views. */
export async function ignoreDuplicateNode(rawArg: unknown): Promise<void> {
	const node = parseDuplicateNodeArg(rawArg);
	if (node === null) {
		void vscode.window.showInformationMessage('Select a duplicate site or cluster to ignore.');
		return;
	}
	const paths = extractIgnorePathsForNode(node);
	if (paths.length === 0) {
		return;
	}

	const defaultReason =
		node.tag === 'site'
			? `Accepted duplicate in ${node.site.path} (${node.cluster.fingerprint})`
			: `Accepted duplicate cluster ${node.cluster.fingerprint}`;
	const entered = await vscode.window.showInputBox({
		prompt: 'Reason for adding path(s) to .kibanignore',
		value: defaultReason,
		validateInput: (val) => (val.trim().length === 0 ? 'Reason must not be empty.' : undefined),
	});
	if (entered === undefined) {
		return;
	}

	const folderUri = vscode.Uri.parse(node.folderUri);
	const ignoreUri = vscode.Uri.joinPath(folderUri, '.kibanignore');
	const result = await applyWorkspaceTextEdit(
		ignoreUri,
		null,
		(existing) => appendKibanIgnorePaths(existing, paths, entered),
		(res) => res.addedPaths.length > 0,
	);
	if (result.addedPaths.length === 0) {
		void vscode.window.showInformationMessage('Selected path(s) are already in .kibanignore.');
		return;
	}
	await vscode.commands.executeCommand('kiban.refresh');
	void vscode.window.showInformationMessage(
		`Added ${result.addedPaths.join(', ')} to .kibanignore.`,
	);
}

/** Opens both ends of a cycle edge side by side. */
export async function openCycleBreakerSideBySide(
	clients: WorkspaceClientManager,
	rawArg: unknown,
): Promise<void> {
	let target = parseCycleBreakerCommandArg(rawArg);
	if (target === null) {
		void vscode.window.showInformationMessage('Select a cycle-breaker edge to open side-by-side.');
		return;
	}
	if (target.fromLine === null) {
		const cached = clients.getCachedArchitecture(target.folderUri);
		if (cached !== null) {
			target = resolveCycleBreakerTarget(
				target.folderUri,
				{
					fromPath: target.fromPath,
					fromUri: target.fromUri,
					toPath: target.toPath,
					toUri: target.toUri,
				},
				cached.dsm.cellEdges,
			);
		}
	}

	const fromDoc = await vscode.workspace.openTextDocument(vscode.Uri.parse(target.fromUri));
	const fromEditor = await vscode.window.showTextDocument(fromDoc, {
		viewColumn: vscode.ViewColumn.One,
		preserveFocus: false,
	});
	const fromZeroLine =
		target.fromLine !== null
			? Math.min(Math.max(0, target.fromLine - 1), Math.max(0, fromDoc.lineCount - 1))
			: 0;
	const fromRange = new vscode.Range(fromZeroLine, 0, fromZeroLine, 0);
	fromEditor.selection = new vscode.Selection(fromRange.start, fromRange.start);
	fromEditor.revealRange(fromRange, vscode.TextEditorRevealType.InCenter);

	const toDoc = await vscode.workspace.openTextDocument(vscode.Uri.parse(target.toUri));
	const toEditor = await vscode.window.showTextDocument(toDoc, {
		viewColumn: vscode.ViewColumn.Two,
		preserveFocus: true,
	});
	const toTop = new vscode.Range(0, 0, 0, 0);
	toEditor.selection = new vscode.Selection(toTop.start, toTop.start);
	toEditor.revealRange(toTop, vscode.TextEditorRevealType.InCenter);
}
