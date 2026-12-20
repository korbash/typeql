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
local prev = t
local out = s.T:with_namespace(O)
out.identifier = t.id.key[1]
local f1 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x1 = f1.x
prev = f1
local f2 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x2 = f2.x
prev = f2
local f3 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x3 = f3.x
prev = f3
local f4 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x4 = f4.x
prev = f4
local f5 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x5 = f5.x
prev = f5
local f6 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x6 = f6.x
prev = f6
local f7 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x7 = f7.x
prev = f7
local f8 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x8 = f8.x
prev = f8
local f9 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x9 = f9.x
prev = f9
local f10 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x10 = f10.x
prev = f10
local f11 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x11 = f11.x
prev = f11
local f12 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x12 = f12.x
prev = f12
local f13 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x13 = f13.x
prev = f13
local f14 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x14 = f14.x
prev = f14
local f15 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x15 = f15.x
prev = f15
local f16 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x16 = f16.x
prev = f16
return out
