local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
tq.set_default_namespace(n)
n.User = tq.dimension{key = tq.Integer}
local User = n.User:with_namespace(n)

User:declare("country", tq.String | nil)
User:declare("name", tq.String | nil)
local u0 = n.User:materialized_as{database = "fixture", table = "RV2_USERS"}
u0.ID = User.id.key[1]
u0.COUNTRY = User.country
w.U_A = u0
local u1 = n.User:materialized_as{database = "fixture", table = "RV2_USERS_B"}
u1.ID = User.id.key[1]
u1.COUNTRY = User.country
u1.NAME = User.name
w.U_B = u1
User:require_storage{from = {w.U_A, w.U_B}}
n.Deal = tq.dimension{key = tq.Integer}
local Deal = n.Deal:with_namespace(n)

Deal:declare("amount", tq.Number)
Deal:declare("note", tq.String | nil)
local d0 = n.Deal:materialized_as{database = "fixture", table = "RV2_DEALS"}
d0.ID = Deal.id.key[1]
d0.AMOUNT = Deal.amount
w.A_DEALS = d0
local d1 = n.Deal:materialized_as{database = "fixture", table = "RV2_DEALS_B"}
d1.ID = Deal.id.key[1]
d1.AMOUNT = Deal.amount
d1.NOTE = Deal.note
w.B_DEALS = d1
Deal:require_storage{from = {w.A_DEALS, w.B_DEALS}}
local pr = tq.product{d = n.Deal:filter(Deal.amount:gt(35)), u = n.User:filter(User.country:is_not(nil))}
local pd = pr.d:with_namespace(n)
local pu = pr.u:with_namespace(n)
O.Pairs = pr
local o = O.Pairs:with_namespace(O)
o.d = pd.id.key[1]
o.note = pd.note
o.u = pu.id.key[1]
o.uname = pu.name
return o
