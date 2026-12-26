local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.T = tq.dimension{key = tq.Integer}
local t = s.T:with_namespace(s)

t:declare("kind", tq.String)
t:declare("x", tq.Integer | nil)
t:declare("code", tq.String | nil)
t:declare("g", tq.Integer)
t:declare("nid", tq.Integer | nil)
t:declare("z", tq.Integer)
local mt = s.T:materialized_as{database = "fixture", table = "RP_T", key = {"ID"}}
mt.ID = t.id.key[1]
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
  s[name] = tq.dimension{key = tq.Integer}
  local k = s[name]:with_namespace(s)
  k.kid = k.id.key[1]
  k:declare("kx", tq.Integer | nil)
  k:declare("kkind", tq.String)
  k:declare("kcode", tq.String | nil)
  local m = s[name]:materialized_as{database = "fixture", table = "RP_T", key = {"ID"}}
  m.ID = k.id.key[1]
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
t.found = t.id.key[1]:inverse(t.nid)
local found = t.found:with_namespace(s)
t.fx = found.x
O.F = s.T:filter(found.id.key[1]:is_not():and_(found.x:gt(0)):or_(t.kind:eq("skip")))
local f = O.F:with_namespace(s)
local other = f.id.key[1]:inverse(t.z + 1):with_namespace(s)
O.G = O.F:filter(other.id.key[1]:is_not())
local out = O.G:with_namespace(O)
out.identifier = t.id.key[1]
out.v = s.T:case{{found.id.key[1]:is_not(), other.fx}}
out.ofx = other.fx
return out
