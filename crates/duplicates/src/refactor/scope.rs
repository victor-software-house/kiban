//! Finds local names, types, `&mut` captures, and return wraps.

use std::collections::{BTreeMap, BTreeSet};

use kiban_syntax::{Node, Parser, lang::Language};

use super::{
    anti_unify::{CloneSite, TokenLeaf},
    mutation::{
        MutationShape, classify_var_mutation, has_mutable_specifier, rust_ident_safe_as_mut_ref,
    },
    oracle::{TypeOracle, query_shared_oracle_annotation},
};

/// One free input and its call-site argument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ResolvedFreeInput {
    pub(super) name: String,
    pub(super) annotation: String,
    pub(super) call_arg: String,
}

/// Return wrap for extracted helpers that propagate exits with `?`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum OutputExitWrap {
    /// Plain return with no `?` exit.
    Plain,
    /// `Option<...>` return.
    Option,
    /// `Result<_, E>` or a single-arg alias like `anyhow::Result<_>`.
    Result {
        /// Wrapper name like `Result` or `anyhow::Result`.
        prefix: String,
        /// Error type for two-arg `Result<T, E>`.
        error_annotation: Option<String>,
    },
}

impl OutputExitWrap {
    pub(super) fn wrap_rust_return_annotation(&self, inner: &str) -> String {
        match self {
            Self::Plain => inner.to_owned(),
            Self::Option => format!("Option<{inner}>"),
            Self::Result {
                prefix,
                error_annotation,
            } => error_annotation.as_ref().map_or_else(
                || format!("{prefix}<{inner}>"),
                |err_ty| format!("{prefix}<{inner}, {err_ty}>"),
            ),
        }
    }

    pub(super) fn wrap_rust_expr(&self, expr: &str) -> String {
        match self {
            Self::Plain => expr.to_owned(),
            Self::Option => format!("Some({expr})"),
            Self::Result {
                prefix: _,
                error_annotation: _,
            } => format!("Ok({expr})"),
        }
    }

    pub(super) const fn needs_try_op(&self) -> bool {
        !matches!(self, Self::Plain)
    }
}

struct EnclosingScope {
    annotations: BTreeMap<String, String>,
    mutable_bindings: BTreeSet<String>,
}

pub(super) fn resolve_free_input_annotations(
    lang: Language,
    sites: &[CloneSite],
    leaf_streams: &[Vec<TokenLeaf>],
    slices: &[&str],
    free_inputs: &[String],
    mut oracle: Option<&mut (dyn TypeOracle + '_)>,
) -> Result<Vec<ResolvedFreeInput>, String> {
    if free_inputs.is_empty() {
        return Ok(Vec::new());
    }
    match lang {
        Language::TypeScript | Language::Tsx | Language::Luau => {
            let canonical_slice = slices.first().copied().unwrap_or("");
            free_inputs
                .iter()
                .map(|name| match classify_var_mutation(lang, name, canonical_slice) {
                    MutationShape::DirectAssign | MutationShape::MutRefBorrow => Err(format!(
                        "free input {name:?} is mutated in the region and cannot be captured by value"
                    )),
                    MutationShape::ReadOnly | MutationShape::MethodOrIndex => {
                        Ok(ResolvedFreeInput {
                            name: name.clone(),
                            annotation: String::new(),
                            call_arg: name.clone(),
                        })
                    }
                })
                .collect()
        }
        Language::Rust
        | Language::Go
        | Language::Swift
        | Language::Nix
        | Language::Bash
        | Language::Toml
        | Language::Yaml => {
            let mut parser = init_parser(lang)?;
            let scopes: Vec<EnclosingScope> = sites
                .iter()
                .map(|site| {
                    extract_enclosing_scope(
                        &mut parser,
                        lang,
                        &site.source,
                        site.byte_start,
                        site.byte_end,
                    )
                })
                .collect();
            let canonical_slice = slices.first().copied().unwrap_or("");
            free_inputs
                .iter()
                .map(|name| {
                    let base_ty = resolve_shared_binding_annotation(
                        lang,
                        name,
                        sites,
                        leaf_streams,
                        &scopes,
                        oracle.as_deref_mut(),
                    )?;
                    promote_mut_capture_if_needed(lang, name, base_ty, canonical_slice, &scopes)
                })
                .collect()
        }
    }
}

fn promote_mut_capture_if_needed(
    lang: Language,
    name: &str,
    base_ty: String,
    canonical_slice: &str,
    scopes: &[EnclosingScope],
) -> Result<ResolvedFreeInput, String> {
    let shape = classify_var_mutation(lang, name, canonical_slice);
    match shape {
        MutationShape::ReadOnly => Ok(ResolvedFreeInput {
            name: name.to_owned(),
            annotation: base_ty,
            call_arg: name.to_owned(),
        }),
        MutationShape::MethodOrIndex if lang == Language::Rust && base_ty.starts_with('&') => {
            Ok(ResolvedFreeInput {
                name: name.to_owned(),
                annotation: base_ty,
                call_arg: name.to_owned(),
            })
        }
        MutationShape::MethodOrIndex if lang == Language::Rust && !base_ty.starts_with('&') => {
            let all_mut_in_caller = scopes
                .iter()
                .all(|scope| scope.mutable_bindings.contains(name));
            if all_mut_in_caller && rust_ident_safe_as_mut_ref(name, canonical_slice) {
                Ok(ResolvedFreeInput {
                    name: name.to_owned(),
                    annotation: format!("&mut {base_ty}"),
                    call_arg: format!("&mut {name}"),
                })
            } else {
                Err(format!(
                    "free input {name:?} is mutated in the region and cannot be promoted to &mut"
                ))
            }
        }
        MutationShape::MethodOrIndex
        | MutationShape::MutRefBorrow
        | MutationShape::DirectAssign => Err(format!(
            "free input {name:?} is mutated in the region and cannot be captured by value"
        )),
    }
}

fn init_parser(lang: Language) -> Result<Parser, String> {
    let mut parser = Parser::new();
    let grammar = lang
        .try_grammar()
        .ok_or_else(|| format!("grammar unavailable for {lang:?}"))?;
    parser
        .set_language(&grammar)
        .map_err(|err| format!("grammar unavailable for {lang:?}: {err}"))?;
    Ok(parser)
}

fn resolve_shared_binding_annotation(
    lang: Language,
    name: &str,
    sites: &[CloneSite],
    leaf_streams: &[Vec<TokenLeaf>],
    scopes: &[EnclosingScope],
    oracle: Option<&mut (dyn TypeOracle + '_)>,
) -> Result<String, String> {
    let syntax_types: Option<Vec<&str>> = scopes
        .iter()
        .map(|scope| scope.annotations.get(name).map(String::as_str))
        .collect();
    if let Some(types) = syntax_types
        && let Some(&first_ty) = types.first()
    {
        return if types.iter().all(|&ty| ty == first_ty) {
            Ok(first_ty.to_owned())
        } else {
            Err(format!(
                "free input {name:?} has differing parameter annotations across sites"
            ))
        };
    }

    let offsets: Option<Vec<usize>> = sites
        .iter()
        .zip(leaf_streams)
        .map(|(site, stream)| {
            stream
                .iter()
                .find(|tok| tok.node_name == "identifier" && tok.text == name)
                .map(|tok| site.byte_start + tok.byte_start)
        })
        .collect();
    offsets
        .as_deref()
        .and_then(|pos| query_shared_oracle_annotation(oracle, lang, sites, pos))
        .ok_or_else(|| {
            format!("cannot prove parameter annotation for free input {name:?} in {lang:?}")
        })
}

/// Returns `true` when any site sits inside a generic function, impl, or trait.
pub(super) fn any_site_in_generic_context(lang: Language, sites: &[CloneSite]) -> bool {
    let Ok(mut parser) = init_parser(lang) else {
        return false;
    };
    sites.iter().any(|site| {
        parser
            .parse(&site.source, None)
            .and_then(|tree| {
                find_enclosing_fn(
                    tree.root_node()
                        .descendant_for_byte_range(site.byte_start, site.byte_end),
                )
                .map(has_generic_context)
            })
            .unwrap_or(false)
    })
}

/// Finds a shared `Result` or `Option` return wrap across Rust sites.
pub(super) fn extract_enclosing_return_wrapper(
    lang: Language,
    sites: &[CloneSite],
) -> OutputExitWrap {
    let Some(mut parser) = (lang == Language::Rust)
        .then(|| init_parser(lang).ok())
        .flatten()
    else {
        return OutputExitWrap::Plain;
    };
    let parsed_wrappers: Option<Vec<OutputExitWrap>> = sites
        .iter()
        .map(|site| extract_site_return_wrapper(&mut parser, site))
        .collect();
    parsed_wrappers
        .and_then(|wrappers| {
            let first = wrappers.first()?;
            wrappers.iter().all(|w| w == first).then(|| first.clone())
        })
        .unwrap_or(OutputExitWrap::Plain)
}

fn extract_site_return_wrapper(parser: &mut Parser, site: &CloneSite) -> Option<OutputExitWrap> {
    let tree = parser.parse(&site.source, None)?;
    let fn_node = find_enclosing_fn(
        tree.root_node()
            .descendant_for_byte_range(site.byte_start, site.byte_end),
    )?;
    let ret_text = fn_node
        .child_by_field_name("return_type")?
        .utf8_text(site.source.as_bytes())
        .ok()?
        .trim();
    Some(parse_rust_fallible_wrapper(ret_text))
}

fn parse_rust_fallible_wrapper(ret_text: &str) -> OutputExitWrap {
    let Some((head, inner)) = split_outer_generics(ret_text) else {
        return OutputExitWrap::Plain;
    };
    match head.rsplit("::").next().unwrap_or(head).trim() {
        "Option" => OutputExitWrap::Option,
        "Result" => {
            let args = split_top_level_commas(inner);
            let error_annotation = args
                .get(1)
                .map(|e| e.trim())
                .filter(|e| is_concrete_rust_annotation(e))
                .map(str::to_owned);
            if args.len() == 1 || error_annotation.is_some() {
                OutputExitWrap::Result {
                    prefix: head.trim().to_owned(),
                    error_annotation,
                }
            } else {
                OutputExitWrap::Plain
            }
        }
        _ => OutputExitWrap::Plain,
    }
}

fn split_outer_generics(ty: &str) -> Option<(&str, &str)> {
    let open = ty.find('<')?;
    let trimmed = ty.trim_end();
    if !trimmed.ends_with('>') {
        return None;
    }
    let head = ty.get(..open)?;
    let inner = trimmed.get(open + 1..trimmed.len() - 1)?;
    Some((head, inner))
}

fn split_top_level_commas(inner: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (idx, b) in inner.bytes().enumerate() {
        match b {
            b'<' | b'(' | b'[' | b'{' => depth += 1,
            b'>' | b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                if let Some(chunk) = inner.get(start..idx) {
                    parts.push(chunk);
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    if let Some(tail) = inner.get(start..) {
        parts.push(tail);
    }
    parts
}

fn find_enclosing_fn(mut cursor: Option<Node<'_>>) -> Option<Node<'_>> {
    while let Some(node) = cursor {
        if matches!(
            node.kind(),
            "function_item" | "function_declaration" | "method_declaration"
        ) {
            return Some(node);
        }
        cursor = node.parent();
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GenericContext {
    Concrete,
    Generic,
}

fn extract_enclosing_scope(
    parser: &mut Parser,
    lang: Language,
    source: &str,
    byte_start: usize,
    byte_end: usize,
) -> EnclosingScope {
    let mut scope = EnclosingScope {
        annotations: BTreeMap::new(),
        mutable_bindings: BTreeSet::new(),
    };
    if let Some(tree) = parser.parse(source, None)
        && let Some(fn_node) = find_enclosing_fn(
            tree.root_node()
                .descendant_for_byte_range(byte_start, byte_end),
        )
    {
        let generics = if has_generic_context(fn_node) {
            GenericContext::Generic
        } else {
            GenericContext::Concrete
        };
        let bytes = source.as_bytes();
        if let Some(params) = fn_node.child_by_field_name("parameters") {
            collect_enclosing_params(lang, params, bytes, generics, &mut scope);
        }
        if let Some(body) = fn_node.child_by_field_name("body") {
            collect_preceding_locals(lang, body, bytes, byte_start, generics, &mut scope);
        }
    }
    scope
}

fn collect_enclosing_params(
    lang: Language,
    params: Node<'_>,
    bytes: &[u8],
    generics: GenericContext,
    scope: &mut EnclosingScope,
) {
    let mut walk = params.walk();
    for child in params.children(&mut walk) {
        match lang {
            Language::Rust if child.kind() == "parameter" => {
                if generics == GenericContext::Concrete
                    && let (Some(pat), Some(ty)) = (
                        child.child_by_field_name("pattern"),
                        child.child_by_field_name("type"),
                    )
                    && let (Ok(name), Ok(ty_text)) = (pat.utf8_text(bytes), ty.utf8_text(bytes))
                {
                    let ty_trimmed = ty_text.trim();
                    let trimmed = name.trim();
                    let is_mut = trimmed.starts_with("mut ")
                        || has_mutable_specifier(child)
                        || pat.kind() == "mut_pattern";
                    let clean_name = trimmed.strip_prefix("mut ").unwrap_or(trimmed);
                    if is_mut {
                        scope.mutable_bindings.insert(clean_name.to_owned());
                    }
                    if is_concrete_rust_annotation(ty_trimmed) {
                        scope
                            .annotations
                            .insert(clean_name.to_owned(), ty_trimmed.to_owned());
                    }
                }
            }
            Language::Go if child.kind() == "parameter_declaration" => {
                if generics == GenericContext::Concrete
                    && let Some(ty_node) = child.child_by_field_name("type")
                    && let Ok(ty_text) = ty_node.utf8_text(bytes)
                {
                    let ty_trimmed = ty_text.trim();
                    let mut fc = child.walk();
                    for name_node in child.children_by_field_name("name", &mut fc) {
                        if let Ok(name) = name_node.utf8_text(bytes) {
                            let clean = name.trim();
                            if !clean.is_empty() && clean != "_" {
                                scope
                                    .annotations
                                    .insert(clean.to_owned(), ty_trimmed.to_owned());
                            }
                        }
                    }
                }
            }
            Language::Rust
            | Language::Go
            | Language::TypeScript
            | Language::Tsx
            | Language::Luau
            | Language::Swift
            | Language::Nix
            | Language::Bash
            | Language::Toml
            | Language::Yaml => {}
        }
    }
}

fn collect_preceding_locals(
    lang: Language,
    body: Node<'_>,
    bytes: &[u8],
    before_byte: usize,
    generics: GenericContext,
    scope: &mut EnclosingScope,
) {
    let mut cursor = body.walk();
    for stmt in body.named_children(&mut cursor) {
        if stmt.start_byte() >= before_byte {
            break;
        }
        match (lang, stmt.kind()) {
            (Language::Rust, "let_declaration") => {
                let pattern = stmt.child_by_field_name("pattern");
                if let Some(pat) = pattern {
                    let mut bound_names = BTreeSet::new();
                    collect_pattern_idents(pat, bytes, &mut bound_names);
                    for bound in &bound_names {
                        scope.annotations.remove(bound);
                        scope.mutable_bindings.remove(bound);
                    }
                }
                if let Some(pat) = pattern
                    && let Some(name) = simple_rust_binding_name(pat, bytes)
                {
                    if pat.kind() == "mut_pattern" || has_mutable_specifier(stmt) {
                        scope.mutable_bindings.insert(name.clone());
                    }
                    if generics == GenericContext::Concrete
                        && let Some(ty) = stmt
                            .child_by_field_name("type")
                            .and_then(|t| t.utf8_text(bytes).ok())
                            .map(str::trim)
                            .filter(|t| is_concrete_rust_annotation(t))
                    {
                        scope.annotations.insert(name, ty.to_owned());
                    }
                }
            }
            (Language::Go, "statement_list") => {
                collect_preceding_locals(lang, stmt, bytes, before_byte, generics, scope);
            }
            (Language::Go, "var_declaration") => {
                collect_go_var_declaration(stmt, bytes, generics, scope);
            }
            (Language::Go, "short_var_declaration") => {
                if let Some(left) = stmt.child_by_field_name("left") {
                    let mut names = BTreeSet::new();
                    collect_pattern_idents(left, bytes, &mut names);
                    for name in names {
                        scope.annotations.remove(&name);
                    }
                }
            }
            _ => {}
        }
    }
}

fn collect_go_var_declaration(
    stmt: Node<'_>,
    bytes: &[u8],
    generics: GenericContext,
    scope: &mut EnclosingScope,
) {
    let mut outer = stmt.walk();
    let container = stmt
        .named_children(&mut outer)
        .find(|child| child.kind() == "var_spec_list")
        .unwrap_or(stmt);
    let mut walk = container.walk();
    for spec in container.named_children(&mut walk) {
        if spec.kind() != "var_spec" {
            continue;
        }
        let ty = (generics == GenericContext::Concrete)
            .then(|| {
                spec.child_by_field_name("type")
                    .and_then(|t| t.utf8_text(bytes).ok())
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
            })
            .flatten();
        let mut fc = spec.walk();
        for name_node in spec.children_by_field_name("name", &mut fc) {
            if let Ok(raw) = name_node.utf8_text(bytes) {
                let clean = raw.trim();
                if !clean.is_empty() && clean != "_" {
                    scope.annotations.remove(clean);
                    if let Some(ty_str) = ty {
                        scope
                            .annotations
                            .insert(clean.to_owned(), ty_str.to_owned());
                    }
                }
            }
        }
    }
}

fn has_generic_context(fn_node: Node<'_>) -> bool {
    let fn_is_generic = fn_node.child_by_field_name("type_parameters").is_some()
        || (fn_node.kind() == "method_declaration"
            && fn_node
                .child_by_field_name("receiver")
                .is_some_and(receiver_has_generic_param));
    if fn_is_generic {
        return true;
    }
    let mut cursor = fn_node.parent();
    while let Some(node) = cursor {
        if matches!(node.kind(), "impl_item" | "trait_item")
            && node.child_by_field_name("type_parameters").is_some()
        {
            return true;
        }
        cursor = node.parent();
    }
    false
}

fn receiver_has_generic_param(root: Node<'_>) -> bool {
    let mut cursor = root.walk();
    loop {
        if cursor.node().kind() == "generic_type" {
            return true;
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() || cursor.node().id() == root.id() {
                return false;
            }
        }
    }
}

pub(super) fn collect_ast_declared_locals(
    root: Node<'_>,
    source: &[u8],
    range_start: usize,
    range_end: usize,
) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        if node.start_byte() >= range_start && node.end_byte() <= range_end {
            match node.kind() {
                "let_declaration" | "for_expression" | "let_condition" | "match_arm" => {
                    if let Some(mut pat) = node.child_by_field_name("pattern") {
                        if pat.kind() == "match_pattern"
                            && let Some(inner) = pat.named_child(0)
                        {
                            pat = inner;
                        }
                        collect_pattern_idents(pat, source, &mut out);
                    }
                }
                "closure_parameters" | "parameters" => {
                    collect_pattern_idents(node, source, &mut out);
                }
                "variable_declarator" | "var_spec" | "parameter_declaration" => {
                    if let Some(name) = node.child_by_field_name("name") {
                        collect_pattern_idents(name, source, &mut out);
                    }
                }
                "short_var_declaration" | "for_in_statement" => {
                    if let Some(left) = node.child_by_field_name("left") {
                        collect_pattern_idents(left, source, &mut out);
                    }
                }
                "range_clause" => {
                    let mut walk = node.walk();
                    let is_short_decl = node.children(&mut walk).any(|child| {
                        !child.is_named() && child.utf8_text(source).ok() == Some(":=")
                    });
                    if is_short_decl && let Some(left) = node.child_by_field_name("left") {
                        collect_pattern_idents(left, source, &mut out);
                    }
                }
                "variable_declaration" => {
                    if let Some(first) = node.named_child(0) {
                        let lhs = if first.kind() == "assignment_statement" {
                            first.named_child(0)
                        } else {
                            Some(first)
                        };
                        if let Some(vars) = lhs {
                            collect_pattern_idents(vars, source, &mut out);
                        }
                    }
                }
                "for_numeric_clause" | "for_generic_clause" => {
                    if let Some(first) = node.named_child(0) {
                        collect_pattern_idents(first, source, &mut out);
                    }
                }
                _ => {}
            }
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return out;
            }
        }
    }
}

pub(super) fn is_concrete_rust_annotation(ty: &str) -> bool {
    !ty.is_empty()
        && !ty.contains('\'')
        && !ty.contains("impl ")
        && !ty.contains("Self")
        && !ty
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .any(|tok| tok == "_")
}

pub(super) fn collect_declared_local_annotations(
    lang: Language,
    root: Node<'_>,
    source: &[u8],
    range_start: usize,
    range_end: usize,
) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if !matches!(lang, Language::Rust | Language::Go) {
        return out;
    }
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        if node.start_byte() >= range_start && node.end_byte() <= range_end {
            match (lang, node.kind()) {
                (Language::Rust, "let_declaration") => {
                    if let (Some(pat), Some(ty)) = (
                        node.child_by_field_name("pattern"),
                        node.child_by_field_name("type"),
                    ) && let Some(name) = simple_rust_binding_name(pat, source)
                        && let Ok(ty_text) = ty.utf8_text(source)
                    {
                        let ty_trimmed = ty_text.trim();
                        if is_concrete_rust_annotation(ty_trimmed) {
                            out.insert(name, ty_trimmed.to_owned());
                        }
                    }
                }
                (Language::Go, "var_spec") => {
                    if let Some(ty) = node.child_by_field_name("type")
                        && let Ok(ty_text) = ty.utf8_text(source)
                    {
                        let ty_trimmed = ty_text.trim();
                        if !ty_trimmed.is_empty() {
                            let mut field_cursor = node.walk();
                            for name_node in node.children_by_field_name("name", &mut field_cursor)
                            {
                                if let Ok(name) = name_node.utf8_text(source) {
                                    let clean = name.trim();
                                    if !clean.is_empty() && clean != "_" {
                                        out.insert(clean.to_owned(), ty_trimmed.to_owned());
                                    }
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return out;
            }
        }
    }
}

fn simple_rust_binding_name(pat: Node<'_>, source: &[u8]) -> Option<String> {
    let ident = match pat.kind() {
        "identifier" => Some(pat),
        "mut_pattern" => {
            let mut cursor = pat.walk();
            pat.named_children(&mut cursor)
                .find(|child| child.kind() == "identifier")
        }
        _ => None,
    }?;
    let text = ident.utf8_text(source).ok()?.trim();
    (!text.is_empty() && text != "_").then(|| text.to_owned())
}

fn collect_pattern_idents(node: Node<'_>, source: &[u8], out: &mut BTreeSet<String>) {
    let mut cursor = node.walk();
    loop {
        let cur = cursor.node();
        if cur.child_count() == 0
            && matches!(cur.kind(), "identifier" | "shorthand_field_identifier")
            && let Ok(text) = cur.utf8_text(source)
            && !text.is_empty()
            && text != "_"
        {
            out.insert(text.to_owned());
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() || cursor.node().id() == node.id() {
                return;
            }
        }
    }
}
