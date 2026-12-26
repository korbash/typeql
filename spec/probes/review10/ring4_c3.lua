
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local N, K = 4, 3
local rows = {}
local id = 0
local pats = {{"1","1","1","1","1"},{"2","b","b","b","b"},{"1","5","b","b","b"},{"1","1","2","b","b"},{"1","1","1","5","b"}}
local val = {["1"]="2026-01-01", ["2"]="2026-01-02", ["5"]="2026-01-05", b="bad"}
for k = 1, K do for _, pat in ipairs(pats) do
  id = id + 1
  local r = {ID = id, K = k}
  for pos = 1, N do local j = (k + pos - 2) % N + 1; r["D" .. j] = val[pat[pos]] end
  for j = N + 1, 5 do r["D" .. j] = "bad" end
  rows[#rows + 1] = r
end end
local Ev, e = base("Ev", tq.Integer, {d1 = tq.String, d2 = tq.String, d3 = tq.String, d4 = tq.String, d5 = tq.String, k = tq.Integer}, rows)
local Cal, cal = base("Cal", tq.Day, {name = tq.String}, {
  {ID = tq.value(tq.Day, "2026-01-01"), NAME = "one"},
  {ID = tq.value(tq.Day, "2026-01-02"), NAME = "two"}})
local ds = {e.d1, e.d2, e.d3, e.d4, e.d5}
local P = {}
for j = 1, N do P[j] = cal.id.key[1]:inverse(ds[j]:to_date()):with_namespace(s).name end
local arms = {}
for i = 1, K do
  local value = P[(i + N - 2) % N + 1]
  for off = N - 2, 0, -1 do
    local p = P[(i + off - 1) % N + 1]
    value = Ev:case{{p:eq("one"), value}, default = "n" .. off}
  end
  arms[i] = {e.k:eq(i), value}
end
local O = tq.file_namespace("output")
local out = Ev:with_namespace(O)
out.identifier = e.id.key[1]
out.label = Ev:case(arms)
return out
