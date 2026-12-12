-- Membership in literals is one IN list, also when a value is null.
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
local t = s.Ev:materialized_as{database = "fixture", table = "LW_EB", key = {"ID"}}
t.ID = ev.id
t.KIND = ev.kind
t.V = ev.v
t.MOMENT = tq.unused
dwh.LW_EB = t
ev:require_storage{from = {dwh.LW_EB}}
local out = s.Ev:with_namespace(O)
out.id = ev.id
out.listed = ev.kind:is("k", "m", "z")
out.small = ev.v:is(1, 2, 3)
return out
