check "ssot/introspect" {
	run = function(ctx)
		local function sorted_keys(tbl)
			local out = {}
			for k, _ in pairs(tbl) do
				table.insert(out, k)
			end
			table.sort(out)
			return out
		end

		local probe = proc.run({ "sh", "-c", "true" })
		local snapshot = {
			ctx = sorted_keys(ctx),
			proc_result = sorted_keys(probe),
			phase2 = {
				git = sorted_keys(git),
				fs = sorted_keys(fs),
				proc = sorted_keys(proc),
				cargo = sorted_keys(cargo),
				toml = sorted_keys(toml),
				yaml = sorted_keys(yaml),
				json = sorted_keys(json),
				env = sorted_keys(env),
			},
			phase1_present = {
				repo = type(repo) == "function",
				use = type(use) == "function",
				disable = type(disable) == "function",
				configure = type(configure) == "function",
				rule = type(rule) == "function",
				check = type(check) == "function",
				tool = type(tool) == "function",
				component = type(component) == "function",
				profile = type(profile) == "function",
				overlay = type(overlay) == "function",
				size_budget = type(size_budget) == "function",
				ignore = type(ignore) == "function",
				sanity = type(sanity) == "function",
				artifacts = type(artifacts) == "function",
				organize_imports = type(organize_imports) == "function",
				task_queue = type(task_queue) == "function",
				grammars = type(grammars) == "function",
			},
		}

		ctx.report({
			path = "kiban.luau",
			line = 1,
			message = json.stringify(snapshot),
		})
	end,
}
