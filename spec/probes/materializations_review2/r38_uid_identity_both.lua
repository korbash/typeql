local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
tq.set_default_namespace(n)
n.User = tq.dimension()
local User = n.User:with_namespace(n)
User:declare("id", tq.Integer, {inverse = true})
User:declare("uid", tq.String, {inverse = true})
User:declare("country", tq.String | nil)
User:declare("name", tq.String | nil)
local u0 = n.User:materialized_as{database = "fixture", table = "RV2_USERS"}
u0.ID = User.id
u0.UID = User.uid
u0.COUNTRY = User.country
w.U_A = u0
local u1 = n.User:materialized_as{database = "fixture", table = "RV2_USERS_B"}
u1.UID = User.uid
u1.NAME = User.name
w.U_B = u1
User:require_storage{from = {w.U_A, w.U_B}}
n.Deal = tq.dimension()
local Deal = n.Deal:with_namespace(n)
Deal:declare("id", tq.Integer, {inverse = true})
Deal:declare("buyer", n.User | nil)
Deal:declare("amount", tq.Number)
local d0 = n.Deal:materialized_as{database = "fixture", table = "RV2_DEALS"}
d0.ID = Deal.id
d0.BUYER_ID = Deal.buyer.id
d0.AMOUNT = Deal.amount
w.DEALS = d0
Deal:require_storage{from = {w.DEALS}}
-- The tables of User share only uid; deals store the buyer by id.
local o = n.Deal:with_namespace(O)
o.id = Deal.id
o.country = Deal.buyer.country
o.name = Deal.buyer.name
return o
