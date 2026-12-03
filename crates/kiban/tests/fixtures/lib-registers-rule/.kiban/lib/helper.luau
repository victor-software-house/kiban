rule "rust/from-lib" {
  lang = "rust",
  on = "string_literal",
  message = "registered from helper module",
}

return true
