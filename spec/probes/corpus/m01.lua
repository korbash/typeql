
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
local t = s.E:materialized_as{database = "db", table = "E"}
t.ID = e.id.key[1]; t.AMOUNT = e.amount; t.LABEL = e.label; t.FLAG = e.flag
dwh.E = t
e:require_storage{from = {dwh.E}}
local out = s.E:with_namespace(O)
out.identifier = e.id.key[1]
out.t = tq.tuple{a = e.amount, l = e.label}
return out
