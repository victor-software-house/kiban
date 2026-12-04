repo {
  default_branch = "main",
  generated = { "Cargo.lock", "CHANGELOG.md" },
}

use { "@std/rust-workspace" }

disable { "rust/placeholder-name" }

component "cli" {
  path = "cli",
  use = { "@std/rust-crate" },
}

component "worker" {
  path = "worker",
  use = { "@std/rust-crate" },
}

profile "pre-push" {
  run = { "custom:fast", "typos" },
}

profile "ci" {
  format = "github",
  run = { "all" },
}

overlay "strict" {
  run = { "custom:heavy" },
}
