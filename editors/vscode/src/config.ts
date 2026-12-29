import { existsSync } from 'node:fs';
import { join } from 'node:path';
import * as z from 'zod';

export const AutoDownloadPolicySchema = z.enum(['prompt', 'always', 'never']);
export type AutoDownloadPolicy = z.infer<typeof AutoDownloadPolicySchema>;

export const ExternalBridgeModeSchema = z.enum(['auto', 'off']);
export type ExternalBridgeMode = z.infer<typeof ExternalBridgeModeSchema>;

export const ServerTraceModeSchema = z.enum(['off', 'messages', 'verbose']);
export type ServerTraceMode = z.infer<typeof ServerTraceModeSchema>;

export const KibanSettingsSchema = z.object({
	enable: z.boolean().default(true).catch(true),
	path: z.string().default('').catch(''),
	autoDownload: AutoDownloadPolicySchema.default('prompt').catch('prompt'),
	enableWithoutConfig: z.boolean().default(false).catch(false),
	codeLensDuplicates: z.boolean().default(true).catch(true),
	diffContextLines: z.int().min(0).max(50).default(3).catch(3),
	showHoleDecorations: z.boolean().default(true).catch(true),
	externalBridge: ExternalBridgeModeSchema.default('auto').catch('auto'),
	traceServer: ServerTraceModeSchema.default('off').catch('off'),
});
export type KibanSettings = z.infer<typeof KibanSettingsSchema>;

export interface ConfigReader {
	get<T>(section: string): T | undefined;
}

export const KIBAN_CONFIG_MARKERS: readonly string[] = [
	'.config/kiban.luau',
	'.config/kiban',
	'kiban.luau',
	'.kiban',
];

/** Checks whether `folderPath` has a Kiban config file or folder. */
export function hasKibanConfig(
	folderPath: string,
	exists: (p: string) => boolean = existsSync,
): boolean {
	return KIBAN_CONFIG_MARKERS.some((marker) => exists(join(folderPath, marker)));
}

/** Checks whether the extension should start for `folderPath`. */
export function shouldActivateForFolder(
	folderPath: string,
	settings: KibanSettings,
	exists: (p: string) => boolean = existsSync,
): boolean {
	if (!settings.enable) {
		return false;
	}
	return settings.enableWithoutConfig || hasKibanConfig(folderPath, exists);
}

/** Reads typed settings from an editor config reader. */
export function readKibanSettings(reader: ConfigReader): KibanSettings {
	return KibanSettingsSchema.parse({
		enable: reader.get<unknown>('enable'),
		path: reader.get<unknown>('path'),
		autoDownload: reader.get<unknown>('autoDownload'),
		enableWithoutConfig: reader.get<unknown>('enableWithoutConfig'),
		codeLensDuplicates: reader.get<unknown>('codeLens.duplicates'),
		diffContextLines: reader.get<unknown>('diff.contextLines'),
		showHoleDecorations: reader.get<unknown>('diff.showHoleDecorations'),
		externalBridge: reader.get<unknown>('lsp.externalBridge'),
		traceServer: reader.get<unknown>('trace.server'),
	});
}
