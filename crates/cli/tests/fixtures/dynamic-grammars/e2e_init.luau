use { "@std/rust" }

grammars {
  on_missing = "error",
  on_abi_mismatch = "error",
  dynamic = {
    sql = {
      library = "__LIB_NAME__",
      extensions = { "sql" },
      sha256 = "__SHA256__",
      statement_containers = { "program" },
      comment_prefixes = { "--" },
      delimiter_kinds = { ",", ";" },
      ignore_node_kinds = { "comment" },
    },
  },
}

configure "duplicates" {
  warn_tokens = 12,
  warn_lines = 3,
  error_tokens = 24,
  error_lines = 6,
}

rule "sql/select-star" {
  lang = "sql",
  on = "star",
  severity = "error",
  message = "avoid SELECT * in SQL queries",
}
