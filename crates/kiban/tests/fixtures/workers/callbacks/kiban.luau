local expected_upvalue = "phase1-upvalue"

check "custom:inspect" {
  run = function(ctx)
    local parsed_json = json.parse(fs.read("data.json"))
    local parsed_toml = toml.parse(fs.read("config.toml"))
    local parsed_yaml = yaml.parse(fs.read("workflow.yml"))
    local echoed = proc.run({ "echo", expected_upvalue })
    local trimmed = string.gsub(echoed.stdout, "%s+$", "")

    if parsed_json.service == "kiban"
      and parsed_toml.tool.max_lines == 40
      and parsed_yaml.name == "Verify"
      and echoed.ok
      and trimmed == expected_upvalue
      and fs.exists("data.json")
    then
      ctx.report({
        path = "data.json",
        line = 2,
        col = 3,
        severity = "error",
        message = "verified upvalue " .. trimmed .. " and structured parsers",
      })
    end
  end,
}

check "custom:secondary" {
  run = function(ctx)
    local has_missing = fs.exists("../outside")
    if not has_missing then
      ctx.report({
        path = "config.toml",
        line = 1,
        col = 1,
        severity = "warn",
        message = "confined fs rejected parent escape",
      })
    end
  end,
}
