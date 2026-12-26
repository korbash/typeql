
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local N, K = 4, 2
local rows = {}
local id = 0
local pats = {{"1","1","1","1","1"},{"2","b","b","b","b"},{"1","5","b","b","b"},{"1","1","2","b","b"},{"1","1","1","5","b"}}
local val = {["1"]="2026-01-01", ["2"]="2026-01-02", ["5"]="2026-01-05", b="2026-01-09"}
for k = 1, K do for _, pat in ipairs(pats) do
  id = id + 1
  local r = {ID = id, K = k}
  for pos = 1, N do local j = (k + pos - 2) % N + 1; r["D" .. j] = val[pat[pos]] end
  for j = N + 1, 5 do r["D" .. j] = "2026-01-09" end
  rows[#rows + 1] = r
end end
local Ev, e = base("Ev", tq.Integer, {d1 = tq.String, d2 = tq.String, d3 = tq.String, d4 = tq.String, d5 = tq.String, k = tq.Integer}, rows)
local Cal, cal = base("Cal", tq.Day, {name = tq.String}, {
  {ID = tq.value(tq.Day, "2026-01-01"), NAME = "one"},
  {ID = tq.value(tq.Day, "2026-01-02"), NAME = "two"}})
local ds = {e.d1, e.d2, e.d3, e.d4, e.d5}
local P = {}
for j = 1, N do P[j] = cal.id.key[1]:inverse(ds[j]:to_date()):with_namespace(s).name end
local function nest(order, last)
  local value = last
  for i = #order, 1, -1 do value = Ev:case{{P[order[i]]:eq("one"), value}, default = "n" .. i} end
  return value
end
local arms = {{e.k:eq(1), nest({1, 2, 3}, P[4])}, {e.k:eq(2), nest({4}, P[1])}}
local O = tq.file_namespace("output")
local out = Ev:with_namespace(O)
out.identifier = e.id.key[1]
out.label = Ev:case(arms)
return out
