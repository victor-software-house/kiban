repo {
  default_branch = "main",
  generated = { "src/generated/**" },
}

use { "@std/rust" }

rule "rust/no-dbg-text" {
  lang = "rust",
  on = "macro_invocation",
  pattern = "dbg!",
  severity = "warn",
  message = "avoid dbg! in source",
}

profile "ci" {
  format = "github",
  run = { "all" },
}
