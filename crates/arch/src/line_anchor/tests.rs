use std::path::Path;

use indoc::indoc;
use kiban_core::plan::Severity;
use regex::Regex;
use rstest::rstest;

use super::check_markdown_content;

#[rstest]
#[case::external_https_ignored("[gh](https://example.com/file.rs#L999)\n", 0)]
#[case::fenced_block_ignored(
    indoc! {"
        ```md
        [missing](nope.rs#L10)
        ```
    "},
    0
)]
#[case::inline_missing_flagged("[missing](does_not_exist.rs#L1-L5)\n", 1)]
#[case::reference_missing_flagged("[ref-missing]: nope.toml#L10\n", 1)]
#[case::mixed_document(
    indoc! {r"
        [gh](https://example.com/file.rs#L999)
        [missing](does_not_exist.rs#L1-L5)
        ```markdown
        [ignored](also_missing.rs#L99)
        ```
        [ref-missing]: nope.toml#L10
    "},
    2
)]
fn line_anchor_cases_flag_only_broken_relative_links(
    #[case] markdown: &str,
    #[case] expected_count: usize,
) {
    let link_re = Regex::new(
        r"\]\(([^)\s]+#L(\d+)(?:-L(\d+))?)\)|^\s*\[[^\]]+\]:\s*([^\s]+#L(\d+)(?:-L(\d+))?)",
    )
    .expect("compile regex");

    let mut diags = Vec::new();
    check_markdown_content(
        Path::new("/nonexistent"),
        "docs/guide.md",
        markdown,
        &link_re,
        Severity::Error,
        &mut diags,
    );
    assert_eq!(
        diags.len(),
        expected_count,
        "unexpected line-anchor diagnostics: {diags:?}"
    );
}
