use { "@std/rust", "@std/workflows", "@std/mise", "@std/openspec" }

configure "rust/structure" {
  warn_lines = 500,
  max_lines = 800,
  warn_dir_files = 8,
  max_dir_files = 12,
}

configure "tombi" {
  indent_width = 4,
}

profile "pre-push" {
  run = { "rust/no-escaped-quote", "workflow/pins" },
}
