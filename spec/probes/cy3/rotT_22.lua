
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local props = {k = tq.Integer}
local n = 22
local rows = {}
for id = 1, n + 1 do
  local row = {ID = id, K = id}
  for i = 1, n do row["D" .. i] = (i == id % n + 1) and "2026-01-03" or "2026-01-02" end
  rows[#rows + 1] = row
end
for i = 1, n do props["d" .. i] = tq.String end
local R, r = base("Ring", tq.Integer, props, rows)
local m = tq.value(tq.Day, "2026-01-02")
local t = {}
for i = 1, n do t[i] = r["d" .. i]:eq("2026-01-02") end
local out = R:with_namespace(tq.file_namespace("output"))
out.identifier = r.id.key[1]
for i = 1, n do
  local v = R:case{{t[(i + n - 2) % n + 1], 1}, default = 0}
  for j = n - 1, 1, -1 do v = R:case{{t[(i + j - 2) % n + 1], v}, default = j} end
  out["x" .. i] = R:case{{r.k:eq(i), v}}
end
return out
