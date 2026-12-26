local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.User = tq.dimension{key = tq.Integer}
local u = s.User:with_namespace(s)
u.uid = u.id.key[1]
u:declare("name", tq.String)
u:declare("flag", tq.Bool)
local tu = s.User:materialized_as{database = "fixture", table = "RR_U", key = {"UID"}}
tu.UID = u.id.key[1]; tu.NAME = u.name; tu.FLAG = u.flag
dwh.Users = tu
u:require_storage{from = {tu}}
s.Sale = tq.dimension{key = tq.Integer}
local e = s.Sale:with_namespace(s)
e.seq = e.id.key[1]
e:declare("user", s.User | nil)
e:declare("amt", tq.Integer | nil)
local ts = s.Sale:materialized_as{database = "fixture", table = "RR_S", key = {"SEQ"}}
ts.SEQ = e.id.key[1]; ts.UID = e.user:with_namespace(s).id.key[1]; ts.AMT = e.amt
dwh.Sales = ts
e:require_storage{from = {ts}}
local user = e.user:with_namespace(s)
O.Rows = s.Sale:filter(e.seq:is_not():and_(user.uid:coalesce(0):ne(-5)))
local out = O.Rows:with_namespace(O)
out.seq = e.seq
out.u = user.uid:coalesce(0)
return out
