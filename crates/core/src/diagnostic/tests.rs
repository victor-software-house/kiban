use std::slice;

use ctl_core::document::{Link, Role, text};
use insta::assert_snapshot;
use rstest::rstest;

use super::{
    Diagnostic, OutputFormat, RelatedLocation, RichText, Span, TextRole,
    diagnostics_to_markdown_document, diagnostics_to_terminal_document, write_diagnostics,
};
use crate::plan::Severity;

fn sample_span(line: usize, col: usize) -> Span {
    Span {
        line,
        column: col,
        end_line: line,
        end_column: col + 4,
        byte_start: 0,
        byte_end: 4,
    }
}

#[rstest]
#[case::plain(TextRole::Plain, Role::Plain, r#""plain""#)]
#[case::heading(TextRole::Heading, Role::Heading, r#""heading""#)]
#[case::success(TextRole::Success, Role::Success, r#""success""#)]
#[case::warning(TextRole::Warning, Role::Warning, r#""warning""#)]
#[case::error(TextRole::Error, Role::Error, r#""error""#)]
#[case::metavar(TextRole::Metavar, Role::Metavar, r#""metavar""#)]
#[case::muted(TextRole::Muted, Role::Muted, r#""muted""#)]
#[case::code(TextRole::Code, Role::Code, r#""code""#)]
#[case::id(TextRole::Id, Role::Id, r#""id""#)]
#[case::strong(TextRole::Strong, Role::Strong, r#""strong""#)]
#[case::emphasis(TextRole::Emphasis, Role::Emphasis, r#""emphasis""#)]
#[case::line_break(TextRole::LineBreak, Role::LineBreak, r#""line_break""#)]
fn text_role_round_trips_serde_and_ctl_core_role(
    #[case] role: TextRole,
    #[case] core_role: Role,
    #[case] expected_json: &str,
) {
    assert_eq!(Role::from(role), core_role);
    assert_eq!(TextRole::from(core_role), role);
    let json = serde_json::to_string(&role).expect("serialize TextRole");
    assert_eq!(json, expected_json);
    let decoded: TextRole = serde_json::from_str(&json).expect("deserialize TextRole");
    assert_eq!(decoded, role);
}

#[rstest]
fn rich_text_json_round_trip_preserves_roles_and_links() {
    let url = Link::new("https://example.com/bok").expect("valid link");
    let rich = RichText::new(text! {
        "Use " code("#[bok(serde)]") " per " link(url) { code("EnumStr") } br strong("done")
    });

    let json = serde_json::to_string(&rich).expect("serialize RichText");
    let decoded: RichText = serde_json::from_str(&json).expect("deserialize RichText");
    assert_eq!(decoded, rich);
    assert_snapshot!(
        decoded.plain_text(),
        @"
        Use #[bok(serde)] per EnumStr
        done
        "
    );
    assert_snapshot!(
        decoded.to_markdown(),
        @r"
        Use `#[bok(serde)]` per [`EnumStr`](https://example.com/bok)\
        **done**
        "
    );
}

#[rstest]
fn diagnostic_markdown_and_terminal_documents_preserve_semantic_spans() {
    let diag = Diagnostic::builder()
        .rule_id("rust/no-duplicate-serde-bok")
        .path("src/lib.rs")
        .span(sample_span(12, 5))
        .severity(Severity::Error)
        .message("")
        .related(vec![RelatedLocation {
            path: "src/types.rs".to_owned(),
            span: sample_span(3, 1),
            message: "also derived here".to_owned(),
        }])
        .build()
        .with_rich_message(text! {
            "Use " code("#[bok(serde)]") " instead of duplicate " code("serde") " attributes"
        })
        .with_rich_note(text! {
            "Enable " code(["#[bok(serde)]", "#[bok(serialize)]"]) " on " code("EnumStr") "."
        });

    assert_snapshot!(
        diag.message,
        @"Use #[bok(serde)] instead of duplicate serde attributes"
    );

    let term_doc = diagnostics_to_terminal_document(slice::from_ref(&diag));
    assert_eq!(term_doc.blocks().len(), 1);

    let md = diagnostics_to_markdown_document(slice::from_ref(&diag)).to_markdown();
    assert_snapshot!(
        md,
        @"
        - **error** [`rust/no-duplicate-serde-bok`] `src/lib.rs:12:5`: Use `#[bok(serde)]` instead of duplicate `serde` attributes
          - **note**: Enable `#[bok(serde)]`, `#[bok(serialize)]` on `EnumStr`.
          - `src/types.rs:3:1`: also derived here
        "
    );

    let mut written = Vec::new();
    write_diagnostics(&[diag], OutputFormat::Markdown, &mut written)
        .expect("write markdown diagnostics");
    assert_eq!(String::from_utf8(written).expect("utf-8"), md);
}
