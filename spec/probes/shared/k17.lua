
-- Union-keyed Target stored by tq.catalog per tagged part.
-- parts: list of {tag, ty = type, cols = {COL = function(native) ... end}, rows = {{COL=..., VALUE=...}}}
-- probe: {props = {name = type}, rows = {{SEQ=..., NAME=...}}, primary = true?}
local n = tq.namespace("k17")
local physical = tq.file_namespace("physical")
tq.use(n)
tq.namespace("probe_k17").build = function(parts, probe_spec)
  local keys
  for _, part in ipairs(parts) do
    local k = tq.product{source = tq.value(tq.String, part.tag), native = part.ty}
    if keys then keys = keys | k else keys = k end
  end
  local layout = tq.Integer
  if probe_spec.primary then layout = keys end
  n.Target = tq.dimension{key = layout}
  local target = n.Target:with_namespace(n)
  local lookup
  if probe_spec.primary then
    lookup = target.id.key
    target.identifier = lookup
    target:declare("value", tq.Integer)
  else
    target:declare("identifier", keys, {inverse = true})
    lookup = target.identifier
    target.value = target.id.key[1]
  end
  local tables = {}
  for _, part in ipairs(parts) do
    local sub = n.Target:filter(lookup.source:eq(part.tag))
    local t = tq.catalog{schema = sub, rows = part.rows}
    for col, fn in pairs(part.cols) do t[col] = fn(lookup.native) end
    if probe_spec.primary then t.VALUE = target.value
    else t.VALUE = target.id.key[1] end
    local name = "T_" .. part.tag:upper()
    physical[name] = t
    tables[#tables + 1] = physical[name]
  end
  target:require_storage{from = tables}
  n.Probe = tq.dimension{key = tq.Integer}
  local probe = n.Probe:with_namespace(n)
  probe.seq = probe.id.key[1]
  local names = {}
  for k in pairs(probe_spec.props) do names[#names + 1] = k end
  table.sort(names)
  for _, name in ipairs(names) do probe:declare(name, probe_spec.props[name] | nil) end
  local input = tq.catalog{schema = n.Probe, rows = probe_spec.rows}
  input.SEQ = probe.id.key[1]
  for _, name in ipairs(names) do input[name:upper()] = probe[name] end
  physical.PROBE = input
  probe:require_storage{from = {physical.PROBE}}
  local f = {n = n, probe = probe, Probe = n.Probe, target = target, Target = n.Target}
  function f.fact(tag, native)
    return lookup:inverse(tq.tuple{source = tag, native = native}):with_namespace(n)
  end
  function f.show(cols)
    local out = n.Probe:with_namespace(tq.file_namespace("out"))
    out.seq = probe.seq
    local ks = {}
    for k in pairs(cols) do ks[#ks + 1] = k end
    table.sort(ks)
    for _, k in ipairs(ks) do out[k] = cols[k] end
    return out
  end
  return f
end
