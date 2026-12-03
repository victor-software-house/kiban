local cyclic = {}
cyclic.self_ref = cyclic

configure "typos" {
  loop = cyclic,
}
