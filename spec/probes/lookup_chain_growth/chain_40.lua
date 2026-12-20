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
local f17 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x17 = f17.x
prev = f17
local f18 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x18 = f18.x
prev = f18
local f19 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x19 = f19.x
prev = f19
local f20 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x20 = f20.x
prev = f20
local f21 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x21 = f21.x
prev = f21
local f22 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x22 = f22.x
prev = f22
local f23 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x23 = f23.x
prev = f23
local f24 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x24 = f24.x
prev = f24
local f25 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x25 = f25.x
prev = f25
local f26 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x26 = f26.x
prev = f26
local f27 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x27 = f27.x
prev = f27
local f28 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x28 = f28.x
prev = f28
local f29 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x29 = f29.x
prev = f29
local f30 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x30 = f30.x
prev = f30
local f31 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x31 = f31.x
prev = f31
local f32 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x32 = f32.x
prev = f32
local f33 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x33 = f33.x
prev = f33
local f34 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x34 = f34.x
prev = f34
local f35 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x35 = f35.x
prev = f35
local f36 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x36 = f36.x
prev = f36
local f37 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x37 = f37.x
prev = f37
local f38 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x38 = f38.x
prev = f38
local f39 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x39 = f39.x
prev = f39
local f40 = t.id.key[1]:inverse(prev.nid):with_namespace(s)
out.x40 = f40.x
prev = f40
return out
