
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local props = {k = tq.Integer}
local row = {ID = 1, K = 1}
local n = 16
for i = 1, n do props["d" .. i] = tq.String; row["D" .. i] = "2026-01-02" end
local R, r = base("Ring", tq.Integer, props, {row})
local m = tq.value(tq.Day, "2026-01-02")
local t = {}
for i = 1, n do t[i] = r["d" .. i]:to_date():eq(m) end
local out = R:with_namespace(tq.file_namespace("output"))
out.identifier = r.id.key[1]
for i = 1, n do out["x" .. i] = R:case{{r.k:eq(i), R:case{{t[i], t[i % n + 1]}}}} end
return out
