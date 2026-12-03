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
s.P1 = E:filter(E.status:eq("paid"):and_(E.amt:gt(5)))
s.P2 = E:filter(E.status:eq("new"))
s.U = s.P1 | s.P2
s.U2 = s.U:filter(E.amt:ne(5))
s.U3 = s.U2:filter(E.text:to_date():gt(tq.value(tq.Day, "2000-01-01")))
local out = s.U3:with_namespace(O)
out.id = E.id
return out
