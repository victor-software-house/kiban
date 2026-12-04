local helper = require("./helper")

use { "@std/rust" }

rule "acme/no-todo-comment" {
	lang = "rust",
	on = "line_comment",
	pattern = helper.needle,
	severity = "error",
	message = "Remove ACME_TODO marker",
}
