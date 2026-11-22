-- The fixtures choose their own axes and levels using ordinary Lua data.
local tq = require('typeql')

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
      local values = keys(view(input))
      local components = {level = table.concat(level, ',')}
      for _, role in ipairs(roles) do
        components[role] = included[role] and values[role] or tq.unit
      end
      return tq.tuple(components)
    end
    local key = key_at(observations)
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
    for i, branch in ipairs(branches) do cases[i] = {branch, branch[name]} end
    rows[name] = rows:case(cases)
  end
  for _, role in ipairs(roles) do project(role) end
  project('level')
  for name in pairs(measures) do project(name) end
  return rows
end
