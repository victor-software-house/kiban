local shared = require("@lib/shared")

check "custom:fast" {
  globs = shared.shared_globs,
  tools = { "shellcheck" },
  run = function()
    error("Phase 1 must never invoke run callbacks")
  end,
  fix = function()
    error("Phase 1 must never invoke fix callbacks")
  end,
}

check "custom:heavy" {
  globs = { "worker/**/*.rs" },
  tools = { "cargo-semver-checks" },
  os = "linux",
  run = function()
    error("Phase 1 must never invoke run callbacks")
  end,
}
