task_queue {
  sources = { "queue.json" },
  schema = {
    items_path = "data.items",
    id_field = "key",
    status_field = "state",
    criteria_field = "notes",
    open_statuses = { "active" },
    closed_statuses = { "shipped" },
  },
  on_unknown_task = "error",
  on_closed_task = "warn",
  on_missing_removal_criteria = "warn",
  removal_criteria_pattern = "remove.*skip",
  require_task_for_rules = { "arch/*" },
  require_task_on_ignore = true,
  on_missing_source = "warn",
  resolve = function(_ctx)
    local raw = fs.read("snapshot.json")
    local data = json.parse(raw)
    return data.rows
  end,
}
