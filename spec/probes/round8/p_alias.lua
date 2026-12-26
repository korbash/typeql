
local s = tq.namespace("clock")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.E = tq.dimension{key = tq.Integer}
local E = s.E

E:declare("moment", tq.Time)
E:declare("status", tq.String | nil)
E:declare("text", tq.String)
E:declare("amt", tq.Integer)
local ev = E:materialized_as{database = "fixture", table = "ev"}
ev.ID = ev.id.key[1]
ev.MOMENT = ev.moment
ev.STATUS = ev.status
ev.TEXT = ev.text
ev.AMT = ev.amt
s.EV = ev
E:require_storage{from = {s.EV}}
s.A = E:filter(E.status:eq("paid"))
s.B = s.A
s.C = s.B:filter(E.text:to_date():gt(tq.value(tq.Day, "2000-01-01")))
local out = s.C:with_namespace(O)
out.identifier = E.id.key[1]
out.d = E.text:to_date()
return out
