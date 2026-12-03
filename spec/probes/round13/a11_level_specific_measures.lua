local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w9")(s, dwh)
local P, p, Cal, cal, Num, num = W.P, W.p, W.Cal, W.cal, W.Num, W.num
local O = tq.file_namespace("output")
local function cn(k) return cal.id:inverse(k):with_namespace(s) end
local function nn(k) return num.id:inverse(k):with_namespace(s) end
local N1, N2, N3 = nn(p.d), nn(p.c), nn(p.v)
local function lcube(roles, levels, names)
  local branches = {}
  for _, L in ipairs(levels) do
    local v = L.src:with_namespace(s)
    local included = {}
    for _, r in ipairs(L.roles) do included[r] = true end
    local comps = {level = table.concat(L.roles, ',')}
    local vals = #L.roles > 0 and L.keys(v) or {}
    for _, r in ipairs(roles) do comps[r] = included[r] and vals[r] or tq.unit end
    local key = tq.tuple(comps)
    local rows = key:image()
    for name, f in pairs(L.measures) do
      if #L.roles == 0 then rows[name] = f(v, nil):at(tq.unit) else rows[name] = f(v, key) end
    end
    branches[#branches + 1] = {rows = rows, measures = L.measures}
  end
  local list = {}
  for i, b in ipairs(branches) do list[i] = b.rows end
  local rows = tq.one_of(list)
  local function project(name)
    local cases = {}
    for _, b in ipairs(branches) do
      if not names[name] or b.measures[name] then cases[#cases + 1] = {rows:is(b.rows), b.rows[name]} end
    end
    rows[name] = rows:case(cases)
  end
  for _, r in ipairs(roles) do project(r) end
  project('level')
  for name in pairs(names) do project(name) end
  return rows
end
local cnt = function(v, key) return v:count{by = key} end
local sm = function(v, key) return v.v:sum{by = key} end

local X = P:filter(p.ok)
return lcube({"a", "b"}, {
  {src = P, roles = {}, measures = {cnt = cnt, sm = sm}},
  {src = X, roles = {"a"}, keys = function(v) return {a = nn(v.d).name} end, measures = {cnt = cnt, k = function(v, key) return v:count{by = key}:ne(-1):choose("K", "?") end}},
  {src = P, roles = {"b"}, keys = function(v) return {b = v.c:eq(1):choose("c1", "cx")} end, measures = {sm = sm}}}, {cnt = true, sm = true, k = true})
