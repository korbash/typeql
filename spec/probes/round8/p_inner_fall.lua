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
E:declare("rank", tq.Integer)
local rk = E:materialized_as{database = "fixture", table = "ranks"}
rk.ID = rk.id
rk.RANK = rk.rank
s.RANKS = rk
E:from{s.EV, s.RANKS}
s.V = E:filter(E.rank:gt(2):and_(E.status:eq("paid")))
s.V2 = s.V:filter(E.text:to_date():gt(tq.value(tq.Day, "2000-01-01")))
s.V3 = s.V2:filter(E.amt:gt(5))
local out = s.V3:with_namespace(O)
out.id = E.id
out.r = E.rank
return out
