pub const ESCAPED_QUOTE: &str = "{\"k\":1}";
pub const ESCAPED_NEWLINE: &str = "line one\nline two";
pub const BARE_MULTI: &str = r#"
repo {
  default_branch = "main",
}
"#;

pub fn indented_and_flush_left() {
    let _ok = indoc! {r#"
        repo {
          default_branch = "main",
        }
    "#};
    let _bad = indoc! {r#"
repo {
  default_branch = "main",
}
"#};
    let _ = dbg!(1);
    let _joined = concat!("alpha", "beta");
}

pub struct WarningKind;

// kiban-ignore: rust/placeholder-name
pub struct SuppressedInfo;

// kiban-ignore: rust/concat-macro
pub const UNUSED_IGNORE_TARGET: usize = 1;

// kiban-ignore
pub const BARE_IGNORE_TARGET: usize = 2;
