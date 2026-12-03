local shared = require("@lib/shared")

tool "typos" {
  bin = "typos",
  globs = { "**/*" },
}

configure "typos" {
  extend_words = shared.extra_words,
}
