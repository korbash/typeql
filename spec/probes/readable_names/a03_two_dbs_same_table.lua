local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.X = tq.dimension()
local x = s.X:with_namespace(s)
x:declare("id", tq.Integer, {inverse = true})
x:declare("v", tq.Integer | nil)
local mx = s.X:materialized_as{database = "fixture", table = "rows", key = {"ID"}}
mx.ID = x.id
mx.V = x.v
dwh.rows = mx
x:require_storage{from = {dwh.rows}}
s.Y = tq.dimension()
local y0 = s.Y:with_namespace(s)
y0:declare("yid", tq.Integer, {inverse = true})
y0:declare("grp", tq.Integer)
local my = s.Y:materialized_as{database = "fixture", table = "aggregate", key = {"ID"}}
my.ID = y0.yid
my.GRP = y0.grp
dwh.aggregate = my
y0:require_storage{from = {dwh.aggregate}}
s.Z = tq.dimension()
local z = s.Z:with_namespace(s)
z:declare("zid", tq.Integer, {inverse = true})
z:declare("w", tq.Integer | nil)
local mz = s.Z:materialized_as{database = "other", table = "rows", key = {"ID"}}
mz.ID = z.zid
mz.V = z.w
dwh.other_rows = mz
z:require_storage{from = {dwh.other_rows}}
local zz = z.zid:inverse(x.id):with_namespace(s)
local out = s.X:with_namespace(O)
out.id = x.id
out.v = x.v
out.w = zz.w
return out
