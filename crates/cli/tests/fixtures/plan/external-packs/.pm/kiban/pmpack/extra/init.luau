check "pmpack/check" {
	run = function(ctx)
		ctx.report({
			path = "src/lib.rs",
			line = 1,
			col = 1,
			severity = "warn",
			message = "pmpack ran on " .. tostring(#ctx.files) .. " file(s)",
		})
	end,
}
