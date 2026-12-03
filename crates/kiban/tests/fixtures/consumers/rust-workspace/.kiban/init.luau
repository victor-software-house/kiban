use { "@std/rust", "@std/workflows", "@std/mise", "@std/openspec" }

configure "rust/structure" {
  warn_lines = 500,
  max_lines = 800,
  max_dir_files = 12,
}

configure "tombi" {
  indent_width = 4,
}

profile "pre-push" {
  checks = { "rust/no-escaped-quote", "workflow/pins" },
}
