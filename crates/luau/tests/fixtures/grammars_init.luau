grammars {
  search_paths = { ".kiban/grammars" },
  on_missing = "warn",
  on_abi_mismatch = "error",
  disable_dynamic = false,
  dynamic = {
    sql = {
      library = {
        darwin_arm64 = "libtree_sitter_sql.dylib",
        linux_x64 = "libtree_sitter_sql.so",
      },
      extensions = { "sql" },
      filenames = {},
      sha256 = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
      statement_containers = { "program", "statement" },
      comment_prefixes = { "--" },
      delimiter_kinds = { ",", ";" },
      ignore_node_kinds = { "comment" },
      skip_node_kinds = { "import_statement" },
    },
  },
}
