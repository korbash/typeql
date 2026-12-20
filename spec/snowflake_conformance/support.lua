
tq.namespace("probe_support").build = function(s, dwh)
  local function base(name, id_type, props, rows)
    s[name] = tq.dimension{key = id_type}
    local D = s[name]
    local v = D:with_namespace(s)
    v.identifier = v.id.key[1]
    local t = tq.catalog{schema = D, rows = rows}
    t.ID = v.id.key[1]
    local names = {}
    for k in pairs(props) do names[#names + 1] = k end
    table.sort(names)
    for _, f in ipairs(names) do v:declare(f, props[f]); t[f:upper()] = v[f] end
    dwh[name:upper()] = t
    v:require_storage{from = {dwh[name:upper()]}}
    return D, v
  end
  return base
end
