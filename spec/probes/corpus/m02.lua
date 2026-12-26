
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
s.E = tq.dimension{key = tq.Integer}
local e = s.E:with_namespace(s)

e:declare("amount", tq.Number | nil)
e:declare("label", tq.String | nil)
e:declare("flag", tq.Bool | nil)
local t1 = s.E:materialized_as{database = "db", table = "E1"}
t1.ID = e.id.key[1]; t1.AMOUNT = e.amount
local t2 = s.E:materialized_as{database = "db", table = "E2"}
t2.ID = e.id.key[1]; t2.LABEL = e.label; t2.FLAG = e.flag
dwh.E1 = t1; dwh.E2 = t2
e:require_storage{from = {dwh.E1, dwh.E2}}
local out = s.E:with_namespace(O)
out.identifier = e.id.key[1]
out.t = tq.tuple(e.amount, e.label, e.flag)
return out
