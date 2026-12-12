
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
s.E = tq.dimension()
local e = s.E:with_namespace(s)
e:declare("id", tq.Integer, {inverse = true})
e:declare("amount", tq.Number | nil)
e:declare("label", tq.String | nil)
e:declare("flag", tq.Bool | nil)
local t1 = s.E:materialized_as{database = "db", table = "E1"}
t1.ID = e.id; t1.AMOUNT = e.amount; t1.FLAG = e.flag
local F = s.E:filter(e.flag:is(true))
local f = F:with_namespace(s)
local t2 = F:materialized_as{database = "db", table = "E2"}
t2.ID = f.id; t2.LABEL = f.label
dwh.E1 = t1; dwh.E2 = t2
e:require_storage{from = {dwh.E1, dwh.E2}}
local out = s.E:with_namespace(O)
out.id = e.id
out.l = e.label
return out
