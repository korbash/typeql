-- Union-keyed Target stored in one table per tagged part.
-- parts: list of {tag, kind, table[, filter]}; kind in int,str,pair,pairi,deep,deep3,ij
local n = tq.namespace("u16")
local physical = tq.file_namespace("physical")
tq.use(n)
local K = {}
K.int = {ty = function() return tq.Integer end, cols = {"ID"}, store = function(t) t.ID = t.identifier.native end,
  key = function(p) return p.n end}
K.num = {ty = function() return tq.Number end, cols = {"ID"}, store = function(t) t.ID = t.identifier.native end,
  key = function(p) return p.n end}
K.str = {ty = function() return tq.String end, cols = {"ID"}, store = function(t) t.ID = t.identifier.native end,
  key = function(p) return p.s end}
K.pair = {ty = function() return tq.product{a = tq.String, b = tq.String} end, cols = {"A", "B"},
  store = function(t) t.A = t.identifier.native.a; t.B = t.identifier.native.b end,
  key = function(p) return tq.tuple{a = p.a, b = p.b} end}
K.pairi = {ty = function() return tq.product{a = tq.Integer, b = tq.Integer} end, cols = {"A", "B"},
  store = function(t) t.A = t.identifier.native.a; t.B = t.identifier.native.b end,
  key = function(p) return tq.tuple{a = p.ai, b = p.bi} end}
K.deep = {ty = function() return tq.product{a = tq.String, d = tq.product{b = tq.String, c = tq.Integer}} end,
  cols = {"A", "B", "C"},
  store = function(t) t.A = t.identifier.native.a; t.B = t.identifier.native.d.b; t.C = t.identifier.native.d.c end,
  key = function(p) return tq.tuple{a = p.a, d = tq.tuple{b = p.b, c = p.c}} end}
K.deep3 = {ty = function() return tq.product{a = tq.String, d = tq.product{b = tq.String, e = tq.product{c = tq.Integer, g = tq.String}}} end,
  cols = {"A", "B", "C", "G"},
  store = function(t) t.A = t.identifier.native.a; t.B = t.identifier.native.d.b; t.C = t.identifier.native.d.e.c; t.G = t.identifier.native.d.e.g end,
  key = function(p) return tq.tuple{a = p.a, d = tq.tuple{b = p.b, e = tq.tuple{c = p.c, g = p.s}}} end}

tq.namespace("probe_u16").build = function(parts, opts)
  opts = opts or {}
  local integer_keys, keys = true, nil
  for _, part in ipairs(parts) do
    if part.kind ~= "int" then integer_keys = false end
    local tags = part.tags or {part.tag}
    for _, tag in ipairs(tags) do
      local k = tq.product{source = tq.value(tq.String, tag), native = K[part.kind].ty()}
      if keys then keys = keys | k else keys = k end
    end
  end
  local key = tq.Integer
  if integer_keys then key = keys end
  n.Target = tq.dimension{key = key}
  local target = n.Target:with_namespace(n)
  if integer_keys then
    target.identifier = target.id.key
    target:declare("value", tq.Integer)
  else
    -- Exercise alternate keys, including incompatible role types.
    target:declare("identifier", keys, {inverse = true})
    target.value = target.id.key[1]
  end
  local tables = {}
  for i, part in ipairs(parts) do
    local cond
    if part.filter then
      cond = part.filter(target)
    elseif part.tags then
      cond = target.identifier.source:eq(part.tags[1])
      for j = 2, #part.tags do cond = cond:or_(target.identifier.source:eq(part.tags[j])) end
    else
      cond = target.identifier.source:eq(part.tag)
    end
    local sub = n.Target:filter(cond)
    local kind = K[part.kind]
    local cols = {}
    if part.tags then cols[1] = "TAG" end
    for _, c in ipairs(kind.cols) do cols[#cols + 1] = c end
    local t = sub:materialized_as{database = "fixture", table = part.table, key = cols}
    if integer_keys then
      if part.tags then t.TAG = t.id.key.source end
      t.ID = t.id.key.native
      t.VALUE = target.value
    else
      if part.tags then t.TAG = t.identifier.source end
      kind.store(t)
      t.VALUE = target.id.key[1]
    end
    physical[part.table] = t
    tables[#tables + 1] = physical[part.table]
  end
  if not opts.skip_requirement then target:require_storage{from = tables} end

  n.Probe = tq.dimension{key = tq.Integer}
  local probe = n.Probe:with_namespace(n)
  probe.seq = probe.id.key[1]
  local props = {tag = tq.String, n = tq.Integer, s = tq.String, a = tq.String, b = tq.String,
    ai = tq.Integer, bi = tq.Integer, c = tq.Integer}
  local names = {"tag", "n", "s", "a", "b", "ai", "bi", "c"}
  for _, name in ipairs(names) do probe:declare(name, props[name] | nil) end
  local input = n.Probe:materialized_as{database = "fixture", table = "PROBE", key = {"SEQ"}}
  input.SEQ = probe.id.key[1]
  for _, name in ipairs(names) do input[name:upper()] = probe[name] end
  physical.PROBE = input
  probe:require_storage{from = {physical.PROBE}}

  local f = {n = n, physical = physical, probe = probe, Probe = n.Probe, target = target, Target = n.Target, K = K}
  function f.key(kind) return K[kind].key(probe) end
  function f.fact(tag, native, population)
    population = population or target
    local lookup = population.identifier
    if integer_keys then lookup = population.id.key end
    return lookup:inverse(tq.tuple{source = tag, native = native}):with_namespace(n)
  end
  function f.show(cols, rows)
    local out = rows or n.Probe:with_namespace(tq.file_namespace("out"))
    out.seq = probe.seq
    local ks = {}
    for k in pairs(cols) do ks[#ks + 1] = k end
    table.sort(ks)
    for _, k in ipairs(ks) do out[k] = cols[k] end
    return out
  end
  return f
end
