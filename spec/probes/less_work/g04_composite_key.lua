local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.T = tq.dimension()
local t = s.T:with_namespace(s)
t:declare("id", tq.Integer, {inverse = true})
t:declare("kind", tq.String)
t:declare("x", tq.Integer | nil)
t:declare("code", tq.String | nil)
t:declare("g", tq.Integer)
t:declare("nid", tq.Integer | nil)
t:declare("z", tq.Integer)
local mt = s.T:materialized_as{database = "fixture", table = "RP_T", key = {"ID"}}
mt.ID = t.id
mt.KIND = t.kind
mt.X = t.x
mt.CODE = t.code
mt.G = t.g
mt.NID = t.nid
mt.Z = t.z
dwh.RP_T = mt
t:require_storage{from = {dwh.RP_T}}
-- a second root over the same table, with an optional storage filter
local function root(name, filter)
  s[name] = tq.dimension()
  local k = s[name]:with_namespace(s)
  k:declare("kid", tq.Integer, {inverse = true})
  k:declare("kx", tq.Integer | nil)
  k:declare("kkind", tq.String)
  k:declare("kcode", tq.String | nil)
  local m = s[name]:materialized_as{database = "fixture", table = "RP_T", key = {"ID"}}
  m.ID = k.kid
  m.X = k.kx
  m.KIND = k.kkind
  m.CODE = k.kcode
  m.G = tq.unused
  m.NID = tq.unused
  m.Z = tq.unused
  if filter then m:with_inverse(filter) end
  dwh["M_" .. name] = m
  k:require_storage{from = {dwh["M_" .. name]}}
  return k
end
s.C = tq.dimension()
local c = s.C:with_namespace(s)
c:declare("id", tq.product{a = tq.Integer, b = tq.Integer}, {inverse = true})
c:declare("v", tq.Integer | nil)
local m = s.C:materialized_as{database = "fixture", table = "RP_C", key = {"A", "B"}}
m.A = m.id.a
m.B = m.id.b
m.V = c.v
dwh.RP_C = m
c:require_storage{from = {dwh.RP_C}}
local out = s.C:with_namespace(O)
out.a = c.id.a
out.b = c.id.b
out.ma = c.v:max{by = c.id.a}:at(c.id.a)
out.sk = c.v:sum{by = c.id}:at(c.id)
return out
