import { defineConfig } from 'tsdown';

export default defineConfig({
	entry: {
		extension: 'src/extension.ts',
	},
	format: 'cjs',
	platform: 'node',
	target: 'node20',
	outDir: 'dist',
	clean: true,
	minify: true,
	sourcemap: true,
	dts: {
		tsconfig: './tsconfig.build.json',
	},
	deps: {
		neverBundle: ['vscode'],
		alwaysBundle: [/^vscode-languageclient(?:\/.*)?$/, 'zod'],
		onlyBundle: [
			'minimatch',
			'semver',
			'vscode-jsonrpc',
			'vscode-languageclient',
			'vscode-languageserver-protocol',
			'vscode-languageserver-textdocument',
			'vscode-languageserver-types',
			'zod',
		],
		onlyImport: ['vscode'],
	},
});
