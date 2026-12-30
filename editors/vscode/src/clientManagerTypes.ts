import type { BinaryResolveOptions, ResolvedBinary } from '@/binary';
import type { KibanSettings } from '@/config';
import type { WorkspaceStateChanged } from '@/protocol';

export interface FolderStateChangeEvent {
	folderUri: string;
	change: WorkspaceStateChanged;
}

export interface DisposableLike {
	dispose(): void;
}

export type EventSubscribe<T> = (listener: (event: T) => void) => DisposableLike;

export interface EventEmitterLike<T> extends DisposableLike {
	readonly event: EventSubscribe<T>;
	fire(data: T): void;
}

export interface OutputChannelLike extends DisposableLike {
	appendLine(value: string): void;
}

export interface UriLike {
	readonly scheme: string;
	readonly fsPath: string;
	toString(): string;
}

export interface WorkspaceFolderLike {
	readonly index: number;
	readonly name: string;
	readonly uri: UriLike;
}

export interface LspClientLike {
	setTrace(mode: KibanSettings['traceServer']): Promise<void>;
	start(): Promise<void>;
	stop(): Promise<void>;
	sendRequest(method: string, params: unknown): Promise<object | null>;
	onNotification(method: string, handler: (params: unknown) => void): void;
}

export interface CreateLanguageClientParams<TFolder extends WorkspaceFolderLike> {
	folder: TFolder;
	binaryPath: string;
	args: ReadonlyArray<string>;
	configWatcher: DisposableLike;
	outputChannel: OutputChannelLike;
}

export interface ClientHostAdapter<TFolder extends WorkspaceFolderLike> {
	readonly globalStoragePath: string;
	getWorkspaceFolders(): ReadonlyArray<TFolder>;
	getWorkspaceFolderForUri(uriString: string): TFolder | undefined;
	getActiveEditorUri(): string | null;
	readSettings(folder?: TFolder): KibanSettings;
	shouldActivateFolder(folderPath: string, settings: KibanSettings): boolean;
	resolveBinary(options: BinaryResolveOptions): Promise<ResolvedBinary | null>;
	createOutputChannel(): OutputChannelLike;
	createEventEmitter<T>(): EventEmitterLike<T>;
	createConfigWatcher(folder: TFolder): DisposableLike;
	createLanguageClient(params: CreateLanguageClientParams<TFolder>): LspClientLike;
	confirmDownload(tag: string, targetDir: string): Promise<'download' | 'locate' | 'cancel'>;
	promptMissingBinary(): Promise<void>;
	promptLocateBinary(): Promise<void>;
	showErrorMessage(message: string): void;
}
