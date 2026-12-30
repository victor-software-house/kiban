import { describe, expect, it } from 'bun:test';
import {
	hasKibanConfig,
	KibanSettingsSchema,
	readKibanSettings,
	shouldActivateForFolder,
} from '@/config';

describe('config and activation markers', () => {
	it('detects all standard Kiban workspace markers', () => {
		for (const marker of ['.config/kiban.luau', '.config/kiban', 'kiban.luau', '.kiban']) {
			const found = hasKibanConfig('/repo', (p) => p === `/repo/${marker}`);
			expect(found).toBe(true);
		}
		expect(hasKibanConfig('/repo', () => false)).toBe(false);
	});

	it('respects enable and enableWithoutConfig gates', () => {
		const defaults = KibanSettingsSchema.parse({});
		expect(shouldActivateForFolder('/repo', defaults, () => false)).toBe(false);
		expect(shouldActivateForFolder('/repo', defaults, (p) => p === '/repo/kiban.luau')).toBe(true);

		const optIn = KibanSettingsSchema.parse({ enableWithoutConfig: true });
		expect(shouldActivateForFolder('/repo', optIn, () => false)).toBe(true);

		const disabled = KibanSettingsSchema.parse({ enable: false, enableWithoutConfig: true });
		expect(shouldActivateForFolder('/repo', disabled, () => true)).toBe(false);
	});

	it('reads typed settings with defaults for missing keys', () => {
		const values = new Map<string, string | number | boolean | null | undefined>([
			['path', '/usr/local/bin/kiban'],
			['autoDownload', 'always'],
			['diff.contextLines', 7],
			['lsp.externalBridge', 'off'],
		]);
		const settings = readKibanSettings({
			get: (section: string) => values.get(section),
		});
		expect(settings.path).toBe('/usr/local/bin/kiban');
		expect(settings.autoDownload).toBe('always');
		expect(settings.diffContextLines).toBe(7);
		expect(settings.externalBridge).toBe('off');
		expect(settings.codeLensDuplicates).toBe(true);
		expect(settings.showHoleDecorations).toBe(true);

		const invalidValues = new Map<string, string | number | boolean | null | undefined>([
			['diff.contextLines', 999],
			['autoDownload', 'invalid'],
			['enable', 'yes'],
		]);
		const recovered = readKibanSettings({
			get: (section: string) => invalidValues.get(section),
		});
		expect(recovered.diffContextLines).toBe(3);
		expect(recovered.autoDownload).toBe('prompt');
		expect(recovered.enable).toBe(true);
	});
});
