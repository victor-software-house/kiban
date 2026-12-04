check {
	id = "pmpack/check",
	run = function(ctx)
		return {
			{
				rule_id = "pmpack/check",
				path = "src/lib.rs",
				line = 1,
				column = 1,
				severity = "warn",
				message = "pmpack ran on " .. tostring(#ctx.files) .. " file(s)",
			},
		}
	end,
}
