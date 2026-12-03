local spec = setmetatable({}, {
  __index = function(_, key)
    if key == "severity" then
      use { "@std/rust" }
      return "warn"
    end
    return nil
  end,
})

rule "rust/reentrant-rule" (spec)
