-- A label computed by a case of literal arms is compared with a literal:
-- the comparison is decided in each arm and becomes a condition on the
-- original column. A case with an arm returning the input keeps its
-- comparison.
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
local label = s.Ev:case{{ev.kind:eq("k"), "kay"}, default = "other"}
local mixed = s.Ev:case{{ev.kind:eq("k"), "kay"}, {ev.v:is_not(), "none"}, default = ev.kind}
O.Rows = s.Ev:filter(label:eq("kay"):or_(mixed:eq("m")))
local out = O.Rows:with_namespace(O)
out.id = ev.id
out.label = label
out.mixed = mixed
return out
