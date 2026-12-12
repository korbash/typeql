
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local Linear = tq.product{order_id = tq.String, item_id = tq.String}
s.E = tq.dimension()
local E = s.E:with_namespace(s)
E:declare("id", tq.Integer, {inverse = true})
E:declare("native", tq.Integer | Linear)
local pi = s.E:filter(E.native:is(tq.Integer))
local ti = tq.catalog{schema = pi, rows = {{ID = 1, NATIVE = 10}, {ID = 2, NATIVE = 9007199254740993}, {ID = 5, NATIVE = 9007199254740992}, {ID = 6, NATIVE = 10}}}
ti.ID = pi:with_namespace(s).id; ti.NATIVE = pi:with_namespace(s).native
dwh.EI = ti
local pl = s.E:filter(E.native:is(Linear))
local tl = tq.catalog{schema = pl, rows = {{ID = 3, O = "o1", I = "i1"}, {ID = 4, O = "o1", I = "i2"}}}
tl.ID = pl:with_namespace(s).id; tl.O = pl:with_namespace(s).native.order_id; tl.I = pl:with_namespace(s).native.item_id
dwh.EL = tl
E:require_storage{from = {dwh.EI, dwh.EL}}
local ord = s.E:case{{E.native:is(Linear), E.native.order_id}}
local img = ord:image{"ord"}
img.n = s.E:count{by = ord}
O:with_fields_in(O).ByOrd = img
local g = s.E:case{{E.native:is(tq.Integer), E.native}}
local img2 = g:image{"num"}
img2.n = s.E:count{by = g}
img2.nxt = img2.num + 1
return img2
