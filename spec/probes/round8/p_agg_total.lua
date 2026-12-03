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
s.V = E:filter(E.status:eq("paid"))
local vv = s.V:with_namespace(s)
s.V2 = s.V:filter(s.V:count{by = vv.status}:at(vv.status):eq(4))
s.V3 = s.V2:filter(E.amt:gt(5))
s.V4 = s.V3:filter(E.text:to_date():gt(tq.value(tq.Day, "2000-01-01")))
local out = s.V4:with_namespace(O)
out.id = E.id
return out
