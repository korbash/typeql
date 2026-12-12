-- A filter over a filter: the inner disjunction contains the outer
-- condition and is absorbed by it.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.Ev = tq.dimension()
local ev = s.Ev:with_namespace(s)
ev:declare("id", tq.Integer, {inverse = true})
ev:declare("kind", tq.String)
ev:declare("v", tq.Integer | nil)
local t = s.Ev:materialized_as{database = "fixture", table = "LW_EA", key = {"ID"}}
t.ID = ev.id
t.KIND = ev.kind
t.V = ev.v
t.MOMENT = tq.unused
dwh.LW_EA = t
ev:require_storage{from = {dwh.LW_EA}}
O.Rows = s.Ev:filter(ev.kind:is("k", "m")):filter(ev.kind:eq("k"))
local out = O.Rows:with_namespace(O)
out.id = ev.id
out.v = ev.v
return out
