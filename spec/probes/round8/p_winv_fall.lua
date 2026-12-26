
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
s.V = E:filter(E.status:eq("paid"))
local vv = s.V:with_namespace(s)
s.V2 = s.V:filter(vv.id.key[1]:row_number{order_by = vv.id.key[1]}:eq(2))
s.V3 = s.V2:filter(E.text:to_date():gt(tq.value(tq.Day, "2000-01-01")))
s.V4 = s.V3:filter(E.amt:ne(7))
local out = s.V4:with_namespace(O)
out.identifier = E.id.key[1]
return out
