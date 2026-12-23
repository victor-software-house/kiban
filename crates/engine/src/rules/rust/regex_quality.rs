//! Regex pattern checks (`rust/regex-quality`) using `regex-syntax` AST.

use std::collections::BTreeSet;
use std::convert::Infallible;
use std::mem;

use kiban_core::diagnostic::Diagnostic;
use kiban_core::plan::Severity;
use kiban_syntax::rust_scope::is_in_rust_test_code;
use kiban_syntax::rust_string::RustString;
use kiban_syntax::{Node, node_span};
use regex_syntax::ast::parse::Parser as AstParser;
use regex_syntax::ast::{
    self, Ast, ClassBracketed, ClassPerlKind, ClassSet, ClassSetItem, Literal, LiteralKind,
};

const RULE_ID: &str = "rust/regex-quality";

pub(super) fn check_regex_quality(
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    if is_in_rust_test_code(path, node, source) {
        return;
    }
    let Some(func) = node.child_by_field_name("function") else {
        return;
    };
    let Ok(func_text) = func.utf8_text(source) else {
        return;
    };
    let Some(call_kind) = match_regex_constructor(func_text) else {
        return;
    };
    let Some(args) = node.child_by_field_name("arguments") else {
        return;
    };

    let mut cursor = args.walk();
    let Some(first_arg) = args.named_children(&mut cursor).next() else {
        return;
    };

    match call_kind {
        CallForm::Single => inspect_pattern_node(path, first_arg, source, out),
        CallForm::Set => inspect_array_patterns(path, first_arg, source, out),
    }
}

#[derive(Debug, Clone, Copy)]
enum CallForm {
    Single,
    Set,
}

fn match_regex_constructor(callee: &str) -> Option<CallForm> {
    let trimmed = callee.trim();
    if trimmed == "Regex::new"
        || trimmed.ends_with("::Regex::new")
        || trimmed == "RegexBuilder::new"
        || trimmed.ends_with("::RegexBuilder::new")
    {
        return Some(CallForm::Single);
    }
    if trimmed == "RegexSet::new" || trimmed.ends_with("::RegexSet::new") {
        return Some(CallForm::Set);
    }
    None
}

fn inspect_array_patterns(path: &str, node: Node<'_>, source: &[u8], out: &mut Vec<Diagnostic>) {
    let target = if node.kind() == "reference_expression" {
        node.child_by_field_name("value").unwrap_or(node)
    } else {
        node
    };
    if target.kind() != "array_expression" {
        return;
    }
    let mut cursor = target.walk();
    for item in target.named_children(&mut cursor) {
        inspect_pattern_node(path, item, source, out);
    }
}

fn inspect_pattern_node(path: &str, node: Node<'_>, source: &[u8], out: &mut Vec<Diagnostic>) {
    let Some(lit) = RustString::from_node(node, source) else {
        return;
    };
    let pattern = if lit.is_raw {
        lit.body
    } else {
        let Some(unescaped) = unescape_basic_string(&lit.body) else {
            return;
        };
        unescaped
    };
    let Ok(parsed) = AstParser::new().parse(&pattern) else {
        return;
    };

    let mut visitor = RegexQualityVisitor::default();
    let Ok(messages) = ast::visit(&parsed, &mut visitor);
    let span = node_span(node);
    for message in messages {
        out.push(Diagnostic {
            rule_id: RULE_ID.to_owned(),
            path: path.to_owned(),
            span,
            severity: Severity::Warn,
            message,
            note: Some("Simplify the regex pattern without changing what it matches.".to_owned()),
            fix: None,
            related: Vec::new(),
        });
    }
}

#[derive(Default)]
struct RegexQualityVisitor {
    findings: Vec<String>,
}

impl ast::Visitor for &mut RegexQualityVisitor {
    type Output = Vec<String>;
    type Err = Infallible;

    fn finish(self) -> Result<Self::Output, Self::Err> {
        Ok(mem::take(&mut self.findings))
    }

    fn visit_pre(&mut self, ast: &Ast) -> Result<(), Self::Err> {
        match ast {
            Ast::Literal(lit) => check_outer_literal(lit, &mut self.findings),
            Ast::ClassBracketed(class) => check_bracketed_class(class, &mut self.findings),
            Ast::Empty(_)
            | Ast::Flags(_)
            | Ast::Dot(_)
            | Ast::Assertion(_)
            | Ast::ClassUnicode(_)
            | Ast::ClassPerl(_)
            | Ast::Repetition(_)
            | Ast::Group(_)
            | Ast::Alternation(_)
            | Ast::Concat(_) => {}
        }
        Ok(())
    }

    fn visit_class_set_item_pre(&mut self, ast: &ClassSetItem) -> Result<(), Self::Err> {
        if let ClassSetItem::Literal(lit) = ast
            && lit.kind == LiteralKind::Superfluous
        {
            self.findings.push(format!(
                "redundant regex escape '\\{}' inside character class",
                lit.c
            ));
        }
        Ok(())
    }
}

fn check_outer_literal(lit: &Literal, out: &mut Vec<String>) {
    let redundant_close = lit.kind == LiteralKind::Meta && lit.c == ']';
    if lit.kind == LiteralKind::Superfluous || redundant_close {
        out.push(format!(
            "redundant regex escape '\\{}'; write '{}' directly",
            lit.c, lit.c
        ));
    }
}

fn check_bracketed_class(class: &ClassBracketed, out: &mut Vec<String>) {
    let ClassSet::Item(item) = &class.kind else {
        return;
    };

    let single = match item {
        ClassSetItem::Union(union) => match union.items.as_slice() {
            [only] => Some(only),
            items => {
                check_duplicate_class_literals(items, out);
                None
            }
        },
        ClassSetItem::Empty(_)
        | ClassSetItem::Literal(_)
        | ClassSetItem::Range(_)
        | ClassSetItem::Ascii(_)
        | ClassSetItem::Unicode(_)
        | ClassSetItem::Perl(_)
        | ClassSetItem::Bracketed(_) => Some(item),
    };

    let Some(single_item) = single else {
        return;
    };

    if !class.negated
        && let ClassSetItem::Literal(lit) = single_item
        && lit.kind == LiteralKind::Verbatim
        && !is_regex_meta(lit.c)
    {
        out.push(format!(
            "single-char class '[{}]' can be simplified to '{}'",
            lit.c, lit.c
        ));
    }

    if class.negated
        && let ClassSetItem::Perl(perl) = single_item
        && !perl.negated
    {
        let (raw, short) = match perl.kind {
            ClassPerlKind::Space => (r"[^\s]", r"\S"),
            ClassPerlKind::Digit => (r"[^\d]", r"\D"),
            ClassPerlKind::Word => (r"[^\w]", r"\W"),
        };
        out.push(format!(
            "negated class '{raw}' can be simplified to '{short}'"
        ));
    }
}

fn check_duplicate_class_literals(items: &[ClassSetItem], out: &mut Vec<String>) {
    let mut seen = BTreeSet::new();
    let mut reported = BTreeSet::new();
    for item in items {
        if let ClassSetItem::Literal(lit) = item
            && !seen.insert(lit.c)
            && reported.insert(lit.c)
        {
            out.push(format!(
                "duplicate literal '{}' inside regex character class",
                lit.c
            ));
        }
    }
}

const fn is_regex_meta(ch: char) -> bool {
    matches!(
        ch,
        '\\' | '.' | '+' | '*' | '?' | '(' | ')' | '|' | '[' | ']' | '{' | '}' | '^' | '$'
    )
}

fn unescape_basic_string(body: &str) -> Option<String> {
    let mut out = String::with_capacity(body.len());
    let mut chars = body.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next()? {
            '\\' => out.push('\\'),
            '"' => out.push('"'),
            '\'' => out.push('\''),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            '0' => out.push('\0'),
            _ => return None,
        }
    }
    Some(out)
}
