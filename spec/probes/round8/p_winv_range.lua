local tq = require("typeql")
local s = tq.namespace("clock")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.E = tq.dimension()
local E = s.E
E:declare("id", tq.Integer, {inverse = true})
E:declare("moment", tq.Time)
E:declare("status", tq.String | nil)
E:declare("text", tq.String)
E:declare("amt", tq.Integer)
local ev = E:materialized_as{database = "fixture", table = "ev"}
ev.ID = ev.id
ev.MOMENT = ev.moment
ev.STATUS = ev.status
ev.TEXT = ev.text
ev.AMT = ev.amt
s.EV = ev
E:from{s.EV}
s.V = E:filter(E.moment:gte(tq.value(tq.Time, "2024-04-01T00:00:00Z")):and_(E.moment:lt(tq.value(tq.Time, "2024-04-01T01:00:00Z"))))
local vv = s.V:with_namespace(s)
s.V2 = s.V:filter(vv.id:row_number{order_by = vv.moment}:eq(1))
s.V3 = s.V2:filter(E.status:eq("paid"))
local out = s.V3:with_namespace(O)
out.id = E.id
out.d = E.text:to_date()
return out
