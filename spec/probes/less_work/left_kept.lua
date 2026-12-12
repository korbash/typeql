-- A filter that accepts a missing value (IS NULL OR ...) keeps the left join.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.Day = tq.dimension()
local d = s.Day:with_namespace(s)
d:declare("day", tq.Integer, {inverse = true})
d:declare("v", tq.Integer | nil)
local t = s.Day:materialized_as{database = "fixture", table = "LW_D", key = {"DAY"}}
t.DAY = d.day
t.V = d.v
dwh.LW_D = t
d:require_storage{from = {dwh.LW_D}}
s.Order = tq.dimension()
local order = s.Order:with_namespace(s)
order:declare("seq", tq.Integer, {inverse = true})
order:declare("src", tq.String)
order:declare("nid", tq.Integer | nil)
local to = s.Order:materialized_as{database = "fixture", table = "LW_O", key = {"SEQ"}}
to.SEQ = order.seq
to.SRC = order.src
to.NID = order.nid
dwh.LW_O = to
order:require_storage{from = {dwh.LW_O}}
order.day = d.day:inverse(order.nid)
local found = order.day:with_namespace(s)
O.Rows = s.Order:filter(found.v:is():or_(found.v:gt(5)))
local out = O.Rows:with_namespace(O)
out.seq = order.seq
out.v = found.v
return out
