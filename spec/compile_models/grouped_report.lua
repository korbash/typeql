-- The fixtures choose their own axes and levels using ordinary Lua data.


tq.namespace('fixture_grouped_report').build = function(source, namespace, keys, roles, levels, measures)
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
