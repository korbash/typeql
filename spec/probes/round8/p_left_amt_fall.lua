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
E:declare("note", tq.String | nil)
local paid = E:filter(E.note:is_not(nil))
local nt = paid:materialized_as{database = "fixture", table = "notes"}
nt.ID = nt.id
nt.NOTE = nt.note
s.NOTES = nt
E:from{s.EV, s.NOTES}
s.V = E:filter(E.amt:gt(4):and_(E.note:is()))
s.V2 = s.V:filter(E.status:is("paid"))
s.V3 = s.V2:filter(E.text:to_date():gt(tq.value(tq.Day, "2000-01-01")))
local out = s.V3:with_namespace(O)
out.id = E.id
out.n = E.note
return out
