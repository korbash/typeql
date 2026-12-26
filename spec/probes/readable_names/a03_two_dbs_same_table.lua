local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.X = tq.dimension{key = tq.Integer}
local x = s.X:with_namespace(s)

x:declare("v", tq.Integer | nil)
local mx = s.X:materialized_as{database = "fixture", table = "rows", key = {"ID"}}
mx.ID = x.id.key[1]
mx.V = x.v
dwh.rows = mx
x:require_storage{from = {dwh.rows}}
s.Y = tq.dimension{key = tq.Integer}
local y0 = s.Y:with_namespace(s)
y0.yid = y0.id.key[1]
y0:declare("grp", tq.Integer)
local my = s.Y:materialized_as{database = "fixture", table = "aggregate", key = {"ID"}}
my.ID = y0.id.key[1]
my.GRP = y0.grp
dwh.aggregate = my
y0:require_storage{from = {dwh.aggregate}}
s.Z = tq.dimension{key = tq.Integer}
local z = s.Z:with_namespace(s)
z.zid = z.id.key[1]
z:declare("w", tq.Integer | nil)
local mz = s.Z:materialized_as{database = "other", table = "rows", key = {"ID"}}
mz.ID = z.id.key[1]
mz.V = z.w
dwh.other_rows = mz
z:require_storage{from = {dwh.other_rows}}
local zz = z.id.key[1]:inverse(x.id.key[1]):with_namespace(s)
local out = s.X:with_namespace(O)
out.identifier = x.id.key[1]
out.v = x.v
out.w = zz.w
return out
