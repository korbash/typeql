local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local report = (function()
return function(source, namespace, keys, roles, levels, measures)
  local function view(rows)
    if namespace then return rows:with_namespace(namespace) end
    return rows
  end
  for _, role in ipairs(roles) do
    source = source:filter(keys(view(source))[role]:is_not())
  end
  local observations = view(source)
  local branches = {}
  for _, level in ipairs(levels) do
    local included = {}
    for _, role in ipairs(level) do included[role] = true end
    local function key_at(input)
      local values = input ~= nil and keys(view(input))
      local components = {level = table.concat(level, ',')}
      for _, role in ipairs(roles) do
        if included[role] then
          components[role] = values[role]
        else
          components[role] = tq.unit
        end
      end
      return tq.tuple(components)
    end
    local key
    if #level == 0 then
      -- Each key component is constant on the singleton Unit population.
      key = key_at()
    else
      key = key_at(observations)
    end
    local rows = key:image()
    for name, measure in pairs(measures) do
      if #level == 0 then
        rows[name] = measure(observations, nil):at(tq.unit)
      else
        rows[name] = measure(observations, key, key_at)
      end
    end
    branches[#branches+1] = rows
  end
  local rows = tq.one_of(branches)
  local function project(name)
    local cases = {}
    for i, branch in ipairs(branches) do cases[i] = {rows:is(branch), branch[name]} end
    rows[name] = rows:case(cases)
  end
  for _, role in ipairs(roles) do project(role) end
  project('level')
  for name in pairs(measures) do project(name) end
  return rows
end
end)()
local D, d = base("D", tq.Integer, {buyer = tq.String | nil, day = tq.String, amt = tq.Integer}, {
  {ID = 1, BUYER = "ann", DAY = "d1", AMT = 10},
  {ID = 2, BUYER = "all", DAY = "d1", AMT = 5},
  {ID = 3, BUYER = "ann", DAY = "d2", AMT = 1},
  {ID = 4, DAY = "d1", AMT = 100},
})
local function roles(input) return {buyer = input.buyer, day = input.day} end
local cube = report(D, s, roles, {"buyer", "day"}, {{}, {"buyer"}, {"day"}, {"buyer", "day"}},
  {total = function(input, key) return input.amt:sum{by = key} end,
   cnt = function(input, key) return input:count{by = key} end})
O:with_fields_in(O).Cube = cube
local out = O.Cube:with_namespace(O)
out.b = cube.buyer
out.dd = cube.day
out.lvl = cube.level
out.t = cube.total
out.n = cube.cnt
out.b_is_unit = cube.buyer:is(tq.Unit)
return out
