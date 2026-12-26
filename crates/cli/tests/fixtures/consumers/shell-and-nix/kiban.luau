use { "@std/shell", "@std/nix", "@std/mise" }

profile "pre-push" {
  run = { "mise/no-nested-mise" },
}
