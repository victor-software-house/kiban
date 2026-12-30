import { existsSync } from 'node:fs';
import { basename } from 'node:path';
import * as vscode from 'vscode';
import type { WorkspaceClientManager } from '@/client';
import { formatCloneUriString, KIBAN_CLONE_SCHEME, parseCloneUriString } from '@/cloneUri';
import type { ClusterCompareResponse, LspRange } from '@/protocol';

interface ActiveCloneDiff {
	folderUri: string;
	compare: ClusterCompareResponse;
	leftUri: vscode.Uri;
	rightUri: vscode.Uri;
	contextLines: number;
	fullFileMode: boolean;
}

export interface ExtractTarget {
	uri: vscode.Uri;
	range: vscode.Range;
}

function toVscodeRange(range: LspRange): vscode.Range {
	return new vscode.Range(
		new vscode.Position(range.start.line, range.start.character),
		new vscode.Position(range.end.line, range.end.character),
	);
}

/** Serves text for focused `kiban-clone://` diff panes. */
export class KibanCloneContentProvider implements vscode.TextDocumentContentProvider {
	private readonly contents = new Map<string, string>();
	private readonly changeEmitter = new vscode.EventEmitter<vscode.Uri>();

	public readonly onDidChange: vscode.Event<vscode.Uri> = this.changeEmitter.event;

	private readonly clients: WorkspaceClientManager;

	public constructor(clients: WorkspaceClientManager) {
		this.clients = clients;
	}

	public setContent(uri: vscode.Uri, text: string): void {
		this.contents.set(uri.toString(), text);
		this.changeEmitter.fire(uri);
	}

	public async provideTextDocumentContent(uri: vscode.Uri): Promise<string> {
		const cached = this.contents.get(uri.toString());
		if (cached !== undefined) {
			return cached;
		}
		const ref = parseCloneUriString(uri.toString());
		if (!ref) {
			return '';
		}
		const rightIdx = ref.siteIndex === 0 ? 1 : 0;
		const compare = await this.clients.getClusterCompare(ref.folderUri, {
			fingerprint: ref.fingerprint,
			leftSiteIndex: ref.siteIndex,
			rightSiteIndex: rightIdx,
			contextLines: ref.contextLines,
		});
		if (!compare) {
			return '';
		}
		const text = compare.left.content;
		this.contents.set(uri.toString(), text);
		return text;
	}

	public dispose(): void {
		this.changeEmitter.dispose();
		this.contents.clear();
	}
}

const DUPLICATE_EXTRACT_ACTION_TITLE = 'Extract shared helper across duplicate sites';
const CODE_ACTION_RESOLVE_COUNT = 20;

/** Opens side-by-side clone diffs, marks holes and gaps, and runs extract previews. */
export class CloneDiffController implements vscode.Disposable {
	private activeDiff: ActiveCloneDiff | null = null;
	private readonly holeDecoration: vscode.TextEditorDecorationType;
	private readonly gapDecoration: vscode.TextEditorDecorationType;
	private readonly disposables: Array<vscode.Disposable> = [];

	private readonly clients: WorkspaceClientManager;
	private readonly contentProvider: KibanCloneContentProvider;

	public constructor(clients: WorkspaceClientManager, contentProvider: KibanCloneContentProvider) {
		this.clients = clients;
		this.contentProvider = contentProvider;
		this.holeDecoration = vscode.window.createTextEditorDecorationType({
			backgroundColor: 'rgba(56, 139, 253, 0.18)',
			border: '1px solid rgba(56, 139, 253, 0.65)',
			borderRadius: '2px',
			overviewRulerColor: 'rgba(56, 139, 253, 0.85)',
			overviewRulerLane: vscode.OverviewRulerLane.Center,
		});
		this.gapDecoration = vscode.window.createTextEditorDecorationType({
			isWholeLine: true,
			backgroundColor: 'rgba(210, 153, 34, 0.16)',
			borderWidth: '0 0 0 3px',
			borderStyle: 'solid',
			borderColor: 'rgba(210, 153, 34, 0.85)',
			overviewRulerColor: 'rgba(210, 153, 34, 0.85)',
			overviewRulerLane: vscode.OverviewRulerLane.Left,
		});
		this.disposables.push(
			vscode.window.onDidChangeVisibleTextEditors(() => {
				this.syncContextAndDecorations();
			}),
			vscode.window.onDidChangeActiveTextEditor(() => {
				this.syncContextAndDecorations();
			}),
			vscode.workspace.onDidCloseTextDocument((doc) => {
				const active = this.activeDiff;
				if (!active) {
					return;
				}
				const closedKey = doc.uri.toString();
				const leftKey = active.fullFileMode
					? vscode.Uri.parse(active.compare.left.uri).toString()
					: active.leftUri.toString();
				const rightKey = active.fullFileMode
					? vscode.Uri.parse(active.compare.right.uri).toString()
					: active.rightUri.toString();
				if (closedKey === leftKey || closedKey === rightKey) {
					this.activeDiff = null;
					this.syncContextAndDecorations();
				}
			}),
		);
	}

	public async openClusterDiff(
		folderUri: string,
		fingerprint: string,
		leftSiteIndex = 0,
		rightSiteIndex = 1,
	): Promise<void> {
		const folder = vscode.workspace.getWorkspaceFolder(vscode.Uri.parse(folderUri));
		const settings = this.clients.readSettings(folder);
		const compare = await this.clients.getClusterCompare(folderUri, {
			fingerprint,
			leftSiteIndex,
			rightSiteIndex,
			contextLines: settings.diffContextLines,
		});
		if (!compare) {
			void vscode.window.showInformationMessage(
				`Duplicate cluster ${fingerprint} is no longer active.`,
			);
			return;
		}
		await this.renderFocusedDiff(folderUri, compare, settings.diffContextLines);
	}

	private async renderFocusedDiff(
		folderUri: string,
		compare: ClusterCompareResponse,
		contextLines: number,
	): Promise<void> {
		const leftUri = vscode.Uri.parse(
			formatCloneUriString({
				fingerprint: compare.fingerprint,
				siteIndex: compare.left.siteIndex,
				fileName: compare.left.path,
				contextLines,
				folderUri,
			}),
		);
		const rightUri = vscode.Uri.parse(
			formatCloneUriString({
				fingerprint: compare.fingerprint,
				siteIndex: compare.right.siteIndex,
				fileName: compare.right.path,
				contextLines,
				folderUri,
			}),
		);
		this.contentProvider.setContent(leftUri, compare.left.content);
		this.contentProvider.setContent(rightUri, compare.right.content);
		this.activeDiff = {
			folderUri,
			compare,
			leftUri,
			rightUri,
			contextLines,
			fullFileMode: false,
		};

		const title = `Kiban T${compare.tier}: ${basename(compare.left.path)}:${compare.left.cloneStartLine} <-> ${basename(compare.right.path)}:${compare.right.cloneStartLine}`;
		await vscode.commands.executeCommand('vscode.diff', leftUri, rightUri, title, {
			preview: true,
		});
		this.syncContextAndDecorations();
	}

	public async toggleContext(): Promise<void> {
		const active = this.activeDiff;
		if (!active) {
			return;
		}
		if (!active.fullFileMode) {
			active.fullFileMode = true;
			const leftDoc = await vscode.workspace.openTextDocument(
				vscode.Uri.parse(active.compare.left.uri),
			);
			const leftEditor = await vscode.window.showTextDocument(leftDoc, {
				viewColumn: vscode.ViewColumn.One,
				preserveFocus: false,
			});
			const leftRange = toVscodeRange(active.compare.left.realRange);
			leftEditor.selection = new vscode.Selection(leftRange.start, leftRange.end);
			leftEditor.revealRange(leftRange, vscode.TextEditorRevealType.InCenter);

			const rightDoc = await vscode.workspace.openTextDocument(
				vscode.Uri.parse(active.compare.right.uri),
			);
			const rightEditor = await vscode.window.showTextDocument(rightDoc, {
				viewColumn: vscode.ViewColumn.Two,
				preserveFocus: true,
			});
			const rightRange = toVscodeRange(active.compare.right.realRange);
			rightEditor.selection = new vscode.Selection(rightRange.start, rightRange.end);
			rightEditor.revealRange(rightRange, vscode.TextEditorRevealType.InCenter);
			this.syncContextAndDecorations();
			return;
		}
		await this.renderFocusedDiff(active.folderUri, active.compare, active.contextLines);
	}

	public async jumpToSide(side: 'left' | 'right'): Promise<void> {
		const active = this.activeDiff;
		if (!active) {
			return;
		}
		const target = side === 'left' ? active.compare.left : active.compare.right;
		await openSourceLocation(target.uri, toVscodeRange(target.realRange));
	}

	public async cyclePeer(): Promise<void> {
		const active = this.activeDiff;
		if (!active || active.compare.siteCount < 3) {
			void vscode.window.showInformationMessage('This duplicate cluster has only two sites.');
			return;
		}
		const leftIdx = active.compare.left.siteIndex;
		let nextRight = (active.compare.right.siteIndex + 1) % active.compare.siteCount;
		if (nextRight === leftIdx) {
			nextRight = (nextRight + 1) % active.compare.siteCount;
		}
		await this.openClusterDiff(active.folderUri, active.compare.fingerprint, leftIdx, nextRight);
	}

	public async previewExtract(target?: ExtractTarget): Promise<void> {
		const resolved = this.resolveExtractTarget(target);
		if (!resolved) {
			void vscode.window.showInformationMessage('Open a duplicate site to preview extraction.');
			return;
		}
		const actions = await vscode.commands.executeCommand<
			ReadonlyArray<vscode.CodeAction | vscode.Command>
		>(
			'vscode.executeCodeActionProvider',
			resolved.uri,
			resolved.range,
			vscode.CodeActionKind.RefactorExtract.value,
			CODE_ACTION_RESOLVE_COUNT,
		);
		let extractEdit: vscode.WorkspaceEdit | null = null;
		let extractTitle = DUPLICATE_EXTRACT_ACTION_TITLE;
		for (const item of actions ?? []) {
			if (
				item.title === DUPLICATE_EXTRACT_ACTION_TITLE &&
				'edit' in item &&
				item.edit !== undefined
			) {
				extractEdit = item.edit;
				extractTitle = item.title;
				break;
			}
		}
		if (extractEdit === null) {
			const activeEditor = vscode.window.activeTextEditor;
			const fallbackReason =
				target === undefined &&
				this.activeDiff !== null &&
				activeEditor !== undefined &&
				this.isEditorInActiveDiff(activeEditor, this.activeDiff)
					? this.activeDiff.compare.notApplicableReason
					: undefined;
			const msg =
				fallbackReason !== undefined && fallbackReason.length > 0
					? `Kiban cannot extract this clone automatically: ${fallbackReason}`
					: 'No extractable duplicate refactoring available at this location.';
			void vscode.window.showInformationMessage(msg);
			return;
		}

		const entries = extractEdit.entries();
		const hasResourceOps =
			extractEdit.size > entries.length ||
			entries.some(([docUri]) => docUri.scheme === 'file' && !existsSync(docUri.fsPath));
		if (hasResourceOps) {
			await vscode.workspace.applyEdit(extractEdit);
			return;
		}

		const previewEdit = new vscode.WorkspaceEdit();
		for (const [docUri, edits] of entries) {
			for (const edit of edits) {
				previewEdit.replace(docUri, edit.range, edit.newText, {
					label: extractTitle,
					needsConfirmation: true,
				});
			}
		}
		await vscode.workspace.applyEdit(previewEdit);
	}

	private isEditorInActiveDiff(editor: vscode.TextEditor, active: ActiveCloneDiff): boolean {
		const key = editor.document.uri.toString();
		if (active.fullFileMode) {
			return [active.compare.left, active.compare.right].some((side) => {
				if (key !== vscode.Uri.parse(side.uri).toString()) {
					return false;
				}
				const overlap = toVscodeRange(side.realRange).intersection(editor.selection);
				return overlap !== undefined && (editor.selection.isEmpty || !overlap.isEmpty);
			});
		}
		return key === active.leftUri.toString() || key === active.rightUri.toString();
	}

	private resolveExtractTarget(target?: ExtractTarget): ExtractTarget | null {
		if (target) {
			return target;
		}
		const editor = vscode.window.activeTextEditor;
		if (this.activeDiff && editor && this.isEditorInActiveDiff(editor, this.activeDiff)) {
			return {
				uri: vscode.Uri.parse(this.activeDiff.compare.left.uri),
				range: toVscodeRange(this.activeDiff.compare.left.realRange),
			};
		}
		if (editor?.document.uri.scheme !== 'file') {
			return null;
		}
		return {
			uri: editor.document.uri,
			range: new vscode.Range(editor.selection.start, editor.selection.end),
		};
	}

	private syncContextAndDecorations(): void {
		const editors = vscode.window.visibleTextEditors;
		const activeFullLeft =
			this.activeDiff !== null && this.activeDiff.fullFileMode
				? vscode.Uri.parse(this.activeDiff.compare.left.uri).toString()
				: null;
		const activeFullRight =
			this.activeDiff !== null && this.activeDiff.fullFileMode
				? vscode.Uri.parse(this.activeDiff.compare.right.uri).toString()
				: null;
		const inCloneDiff = editors.some(
			(ed) =>
				ed.document.uri.scheme === KIBAN_CLONE_SCHEME ||
				(activeFullLeft !== null &&
					(ed.document.uri.toString() === activeFullLeft ||
						ed.document.uri.toString() === activeFullRight)),
		);
		void vscode.commands.executeCommand('setContext', 'kiban.inCloneDiff', inCloneDiff);

		const active = this.activeDiff;
		if (!active || active.fullFileMode) {
			for (const editor of editors) {
				editor.setDecorations(this.holeDecoration, []);
				editor.setDecorations(this.gapDecoration, []);
			}
			return;
		}

		const folder = vscode.workspace.getWorkspaceFolder(vscode.Uri.parse(active.folderUri));
		const showDecorations = this.clients.readSettings(folder).showHoleDecorations;
		const leftKey = active.leftUri.toString();
		const rightKey = active.rightUri.toString();

		for (const editor of editors) {
			const uriKey = editor.document.uri.toString();
			if (!showDecorations || (uriKey !== leftKey && uriKey !== rightKey)) {
				editor.setDecorations(this.holeDecoration, []);
				editor.setDecorations(this.gapDecoration, []);
				continue;
			}
			const isLeft = uriKey === leftKey;
			const holeOpts: Array<vscode.DecorationOptions> = active.compare.holes.map((hole) => {
				const range = toVscodeRange(isLeft ? hole.leftRange : hole.rightRange);
				const hover = new vscode.MarkdownString();
				hover.appendMarkdown(
					`**Parameter \`$${hole.paramName}\`**\n\n- Left: \`${hole.leftText}\`\n- Right: \`${hole.rightText}\``,
				);
				return { range, hoverMessage: hover };
			});
			const gapOpts: Array<vscode.DecorationOptions> = active.compare.gaps
				.filter((gap) => (isLeft ? gap.side === 'left' : gap.side === 'right'))
				.map((gap) => {
					const lineIdx = Math.min(gap.line, Math.max(0, editor.document.lineCount - 1));
					const range = new vscode.Range(lineIdx, 0, lineIdx, 0);
					const label = gap.reason === 'inserted' ? 'Inserted gapped line' : 'Deleted gapped line';
					return { range, hoverMessage: new vscode.MarkdownString(`**${label}**`) };
				});
			editor.setDecorations(this.holeDecoration, holeOpts);
			editor.setDecorations(this.gapDecoration, gapOpts);
		}
	}

	public dispose(): void {
		this.holeDecoration.dispose();
		this.gapDecoration.dispose();
		for (const disposable of this.disposables) {
			disposable.dispose();
		}
	}
}

/** Opens a file and centers `range` in the editor. */
export async function openSourceLocation(uriString: string, range?: vscode.Range): Promise<void> {
	const uri = vscode.Uri.parse(uriString);
	const doc = await vscode.workspace.openTextDocument(uri);
	const editor = await vscode.window.showTextDocument(doc, { preview: true });
	if (range) {
		editor.selection = new vscode.Selection(range.start, range.start);
		editor.revealRange(range, vscode.TextEditorRevealType.InCenter);
	}
}
