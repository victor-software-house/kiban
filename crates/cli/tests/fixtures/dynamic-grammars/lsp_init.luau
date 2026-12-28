grammars {
  dynamic = {
    sql = {
      library = "__SQL_LIB_PATH__",
      extensions = { "sql" },
      comment_prefixes = { "--" },
    },
  },
}

rule "sql/select-star" {
  lang = "sql",
  on = "star",
  severity = "error",
  message = "avoid SELECT *",
}
