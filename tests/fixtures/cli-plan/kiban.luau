use { "@std/rust" }

tool "typos" {
  bin = "typos",
  globs = { "**/*" },
}

profile "fast" {
  run = { "typos" },
}
