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
local function mcube(roles, levels, measures)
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
    for name, m in pairs(measures) do
      if #L.roles == 0 then rows[name] = m(v, nil):at(tq.unit) else rows[name] = m(v, key) end
    end
    branches[#branches + 1] = rows
  end
  local rows = tq.one_of(branches)
  local function project(name)
    local cases = {}
    for i, b in ipairs(branches) do cases[i] = {rows:is(b), b[name]} end
    rows[name] = rows:case(cases)
  end
  for _, r in ipairs(roles) do project(r) end
  project('level')
  for name in pairs(measures) do project(name) end
  return rows
end
local M = {cnt = function(v, key) return v:count{by = key} end, sm = function(v, key) return v.v:sum{by = key} end}

local X = P:filter(p.ok:eq(true))
local Y = P:filter(p.c:eq(1))
local M2 = {cnt = function(v, key) return v:count{by = key} end, u = function(v, key) return cn(v.ds:to_date()).name:uniq{by = key} end}
return mcube({"a", "b"}, {{src = X, roles = {}}, {src = X, roles = {"a"}, keys = function(v) return {a = v.c} end},
  {src = Y, roles = {"b"}, keys = function(v) return {b = v.ok} end}}, M2)
