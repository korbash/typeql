
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local D, d = base("D", tq.Integer, {s = tq.String | nil}, {
  {ID = 1, S = 'q"uote'}, {ID = 2, S = 'back\\slash'}, {ID = 3, S = "new\nline"},
  {ID = 4, S = "tab\there"}, {ID = 5, S = "ctl\1\31x"}, {ID = 6, S = "Привет ☃ 😀"},
  {ID = 7, S = "all"}, {ID = 8, S = "null"}, {ID = 9, S = ""}, {ID = 10},
  {ID = 11, S = "cr\rdel\127"}, {ID = 12, S = "u2028\u{2028}x"}, {ID = 13, S = "</script>/"}})
local out = D:with_namespace(O)
out.identifier = d.id.key[1]
out.p = tq.tuple(d.id.key[1], d.s)
out.n = tq.tuple{k = d.s, u = tq.unit}
return out
