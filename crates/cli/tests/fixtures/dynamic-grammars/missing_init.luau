use { "@std/rust" }

grammars {
  on_missing = "warn",
  on_abi_mismatch = "error",
  dynamic = {
    missinglang = {
      library = "definitely_missing_grammar.so",
      extensions = { "mlang" },
    },
    badabi = {
      library = "__BAD_ABI_PATH__",
      extensions = { "bad" },
    },
  },
}
