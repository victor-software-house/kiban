rule "rust/custom-rule" {
  lang = "rust",
  on = "string_literal",
  severity = "warn",
  message = "demo rule",
}
