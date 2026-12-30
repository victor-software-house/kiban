import * as vscode from 'vscode';
import type { WorkspaceClientManager } from '@/client';
import { buildCodeLensSpecsForDocument } from '@/codeLensSpecs';

/** Shows Compare and Extract links above duplicate spans. */
export class DuplicateCodeLensProvider implements vscode.CodeLensProvider, vscode.Disposable {
	private readonly changeEmitter = new vscode.EventEmitter<void>();
	private readonly disposables: Array<vscode.Disposable> = [];

	public readonly onDidChangeCodeLenses: vscode.Event<void> = this.changeEmitter.event;

	private readonly clients: WorkspaceClientManager;

	public constructor(clients: WorkspaceClientManager) {
		this.clients = clients;
		this.disposables.push(
			clients.onDidStateChange((ev) => {
				if (ev.change.kind === 'duplicates') {
					this.changeEmitter.fire();
				}
			}),
			clients.onDidClientsChange(() => this.changeEmitter.fire()),
		);
	}

	public refresh(): void {
		this.changeEmitter.fire();
	}

	public async provideCodeLenses(document: vscode.TextDocument): Promise<Array<vscode.CodeLens>> {
		if (document.uri.scheme !== 'file') {
			return [];
		}
		const folder = this.clients.folderForUri(document.uri);
		if (!folder) {
			return [];
		}
		if (!this.clients.readSettings(folder).codeLensDuplicates) {
			return [];
		}
		const folderUri = folder.uri.toString();
		const dups =
			this.clients.getCachedDuplicates(folderUri, 'roi') ??
			(await this.clients.getWorkspaceDuplicates(folderUri, { groupBy: 'roi' }));
		if (!dups) {
			return [];
		}
		const specs = buildCodeLensSpecsForDocument(document.uri.toString(), dups.clusters, (uri) =>
			vscode.Uri.parse(uri).toString(),
		);
		return specs.map((spec) => {
			const range = new vscode.Range(
				new vscode.Position(spec.range.start.line, spec.range.start.character),
				new vscode.Position(spec.range.end.line, spec.range.end.character),
			);
			const args =
				spec.command === 'kiban.diff.compareCluster'
					? [folderUri, spec.fingerprint, spec.siteIndex, spec.peerIndex]
					: [{ uriString: spec.siteUri, range: spec.range }];
			return new vscode.CodeLens(range, {
				title: spec.title,
				command: spec.command,
				arguments: args,
			});
		});
	}

	public dispose(): void {
		this.changeEmitter.dispose();
		for (const d of this.disposables) {
			d.dispose();
		}
	}
}
