
-- Union-keyed Target stored by tq.catalog per tagged part.
-- parts: list of {tag, ty = type, cols = {COL = function(native) ... end}, rows = {{COL=..., VALUE=...}}}
-- probe: {props = {name = type}, rows = {{SEQ=..., NAME=...}}}
local n = tq.namespace("k17")
local physical = tq.file_namespace("physical")
tq.use(n)
tq.namespace("probe_k17").build = function(parts, probe_spec)
  local keys
  for _, part in ipairs(parts) do
    local k = tq.product{source = tq.value(tq.String, part.tag), native = part.ty}
    if keys then keys = keys | k else keys = k end
  end
  n.Target = tq.dimension()
  local target = n.Target:with_namespace(n)
  target:declare("id", keys, {inverse = true})
  target:declare("value", tq.Integer)
  local tables = {}
  for _, part in ipairs(parts) do
    local sub = n.Target:filter(target.id.source:eq(part.tag))
    local t = tq.catalog{schema = sub, rows = part.rows}
    for col, fn in pairs(part.cols) do t[col] = fn(t.id.native) end
    t.VALUE = target.value
    local name = "T_" .. part.tag:upper()
    physical[name] = t
    tables[#tables + 1] = physical[name]
  end
  target:require_storage{from = tables}
  n.Probe = tq.dimension()
  local probe = n.Probe:with_namespace(n)
  probe:declare("seq", tq.Integer, {inverse = true})
  local names = {}
  for k in pairs(probe_spec.props) do names[#names + 1] = k end
  table.sort(names)
  for _, name in ipairs(names) do probe:declare(name, probe_spec.props[name] | nil) end
  local input = tq.catalog{schema = n.Probe, rows = probe_spec.rows}
  input.SEQ = probe.seq
  for _, name in ipairs(names) do input[name:upper()] = probe[name] end
  physical.PROBE = input
  probe:require_storage{from = {physical.PROBE}}
  local f = {n = n, probe = probe, Probe = n.Probe, target = target, Target = n.Target}
  function f.fact(tag, native)
    return target.id:inverse(tq.tuple{source = tag, native = native}):with_namespace(n)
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
