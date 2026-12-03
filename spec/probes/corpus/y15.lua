local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local D, d = base("D", tq.Integer, {m = tq.Month | nil, w = tq.Week | nil, q = tq.Quarter | nil}, {{ID = 1, M = "2026-03-01", W = "2026-03-02", Q = "2026-04-01"}, {ID = 2}})
local out = D:with_namespace(O)
out.id = d.id
out.m = d.m:to_number()
out.q = d.q:to_number()
return out
