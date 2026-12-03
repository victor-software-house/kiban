-- Standard kiban Luau type declarations for luau-lsp (`luau-lsp.platform.type = "standard"`).

export type Severity = "error" | "warn" | "warning" | "off"
export type TargetOs = "macos" | "linux"
export type OutputFormat = "terminal" | "github" | "json"
export type StringOrList = string | { string }

export type RepoSpec = {
	default_branch: string?,
	generated: { string }?,
}

export type RuleSpec = {
	lang: string?,
	files: StringOrList?,
	on: string?,
	pattern: string?,
	severity: Severity?,
	message: string?,
	match: ((node: SyntaxNode, report: (diag: DiagnosticInput) -> ()) -> ())?,
}

export type DiagnosticInput = {
	path: string,
	message: string,
	line: number?,
	col: number?,
	end_line: number?,
	end_col: number?,
	severity: Severity?,
	rule_id: string?,
	note: string?,
}

export type CheckContext = {
	root: string,
	check_id: string,
	files: { string },
	report: (diag: DiagnosticInput) -> (),
}

export type CheckSpec = {
	os: TargetOs?,
	globs: StringOrList?,
	tools: StringOrList?,
	cmd: StringOrList?,
	run: ((ctx: CheckContext) -> ())?,
	fix: ((ctx: CheckContext) -> ())?,
}

export type ToolAdapterSpec = {
	bin: string?,
	globs: StringOrList?,
}

export type ComponentSpec = {
	path: string,
	use: StringOrList?,
}

export type ProfileSpec = {
	os: TargetOs?,
	format: OutputFormat?,
	run: StringOrList?,
}

export type OverlaySpec = {
	disable: StringOrList?,
	run: StringOrList?,
}

export type SyntaxNode = {
	text: (self: SyntaxNode) -> string,
	line_count: (self: SyntaxNode) -> number,
	in_test_code: (self: SyntaxNode) -> boolean,
	as_rust_string: (self: SyntaxNode) -> string?,
	to_raw_string: (self: SyntaxNode) -> string?,
}

export type ProcResult = {
	status: number,
	ok: boolean,
	stdout: string,
	stderr: string,
}

export type GitApi = {
	changed_files: (base_branch: string?) -> { string },
	tracked_files: () -> { string },
	head_sha: () -> string,
	status: () -> { string },
}

export type FsApi = {
	read: (path: string) -> string,
	exists: (path: string) -> boolean,
	glob: (pattern: string) -> { string },
	stat: (path: string) -> { size: number, is_file: boolean, is_dir: boolean },
}

export type ProcApi = {
	run: (argv: { string }, opts: { cwd: string?, env: { [string]: string }? }?) -> ProcResult,
}

export type CargoApi = {
	metadata: () -> { [string]: any },
	workspace_members: () -> { string },
}

export type TomlApi = {
	parse: (input: string) -> any,
}

export type YamlApi = {
	parse: (input: string) -> any,
}

export type JsonApi = {
	parse: (input: string) -> any,
	encode: (input: any) -> string,
}

export type EnvApi = {
	get: (name: string) -> string?,
}

declare function repo(spec: RepoSpec): ()
declare function use(packs: { string }): ()
declare function disable(ids: { string }): ()
declare function configure(id: string): (config: { [string]: any }) -> ()
declare function rule(id: string): (spec: RuleSpec) -> ()
declare function check(id: string): (spec: CheckSpec) -> ()
declare function tool(id: string): (spec: ToolAdapterSpec) -> ()
declare function component(name: string): (spec: ComponentSpec) -> ()
declare function profile(name: string): (spec: ProfileSpec) -> ()
declare function overlay(name: string): (spec: OverlaySpec) -> ()

declare git: GitApi
declare fs: FsApi
declare proc: ProcApi
declare cargo: CargoApi
declare toml: TomlApi
declare yaml: YamlApi
declare json: JsonApi
declare env: EnvApi
