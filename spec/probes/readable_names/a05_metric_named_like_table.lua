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
local y = y0.yid:inverse(x.id):with_namespace(s)
x.aggregate = y.grp
x.rows = x.id:count{by = x.aggregate}:at(x.aggregate)
local out = s.X:with_namespace(O)
out.id = x.id
out.aggregate = x.aggregate
out.rows = x.rows
out.other = y.yid:is_not()
return out
