use { "@std/shell", "@std/nix", "@std/mise", "@std/workflows" }

profile "pre-push" {
  run = { "workflow/pins", "mise/no-nested-mise" },
}
