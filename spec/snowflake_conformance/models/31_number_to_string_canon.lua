
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local A, a = base("A", tq.Integer, {x = tq.Number}, {
  {ID = 1, X = 0.1}, {ID = 2, X = 2}, {ID = 3, X = 0.125}})
local out = A:with_namespace(O)
out.identifier = a.id.key[1]
out.txt = a.x:to_string()
-- Non-integral native text is checked by numeric round-trip, not spelling.
out.is01 = a.x:to_string():to_number():eq(0.1)
out.is2 = a.x:to_string():eq("2")
out.half = (a.x / 2):to_string()
local k = a.x:to_string()
out.n = A:count{by = k}:at(a.x:to_string())
return out
