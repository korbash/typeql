local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.User = tq.dimension{key = tq.Integer}
local User = n.User:with_namespace(n)

User:declare("uid", tq.String, {inverse = true})
User:declare("country", tq.String | nil)
User:declare("name", tq.String | nil)
n.Deal = tq.dimension{key = tq.Integer}
local Deal = n.Deal:with_namespace(n)

Deal:declare("buyer", n.User | nil)
Deal:declare("amount", tq.Number)
local u = n.User:materialized_as{database = "fixture", table = "MR_USERS"}
u.ID = User.id.key[1]
u.UID = User.uid
u.COUNTRY = User.country
w.USERS = u
local m = n.User:materialized_as{database = "fixture", table = "MR_USER_NAMES"}
m.ID = User.id.key[1]
m.UID = User.uid
m.NAME = User.name
w.USER_NAMES = m
User:require_storage{from = {w.USERS, w.USER_NAMES}}
n.Vip = n.User:filter(User.country:eq("ru"))
Deal:declare("vip", n.Vip | nil)
local a = n.Deal:materialized_as{database = "fixture", table = "MR_DEALS"}
a.ID = Deal.id.key[1]
a.AMOUNT = Deal.amount
a.BUYER_ID = Deal.buyer.id.key[1]
a.VIP_ID = Deal.vip.id.key[1]
w.A_DEALS = a
local b = n.Deal:materialized_as{database = "fixture", table = "MR_DEALS"}
b.ID = Deal.id.key[1]
b.NOTE = tq.unused
w.B_OTHER = b
Deal:require_storage{from = {w.A_DEALS, w.B_OTHER}}
local o = n.Deal:with_namespace(O)
o.identifier = Deal.id.key[1]
o.vip = Deal.vip.id.key[1]
o.vip_name = Deal.vip.name
return o
