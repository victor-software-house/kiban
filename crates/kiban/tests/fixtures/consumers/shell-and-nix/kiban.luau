use { "@std/shell", "@std/nix", "@std/mise", "@std/workflows" }

profile "pre-push" {
  checks = { "workflow/pins", "mise/no-nested-mise" },
}
