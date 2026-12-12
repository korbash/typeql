local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.User = tq.dimension()
local User = n.User:with_namespace(n)
User:declare("id", tq.Integer, {inverse = true})
User:declare("uid", tq.String, {inverse = true})
User:declare("country", tq.String | nil)
User:declare("name", tq.String | nil)
n.Deal = tq.dimension()
local Deal = n.Deal:with_namespace(n)
Deal:declare("id", tq.Integer, {inverse = true})
Deal:declare("buyer", n.User | nil)
Deal:declare("amount", tq.Number)
local u = n.User:materialized_as{database = "fixture", table = "MR_USERS"}
u.ID = User.id
u.UID = User.uid
u.COUNTRY = User.country
w.USERS = u
local m = n.User:materialized_as{database = "fixture", table = "MR_USER_NAMES"}
m.ID = User.id
m.UID = User.uid
m.NAME = User.name
w.USER_NAMES = m
User:require_storage{from = {w.USERS, w.USER_NAMES}}
n.Vip = n.User:filter(User.country:eq("ru"))
Deal:declare("vip", n.Vip | nil)
local a = n.Deal:materialized_as{database = "fixture", table = "MR_DEALS"}
a.ID = Deal.id
a.AMOUNT = Deal.amount
a.BUYER_ID = Deal.buyer.id
a.VIP_ID = Deal.vip.id
w.A_DEALS = a
local b = n.Deal:materialized_as{database = "fixture", table = "MR_DEALS"}
b.ID = Deal.id
b.NOTE = tq.unused
w.B_OTHER = b
Deal:require_storage{from = {w.A_DEALS, w.B_OTHER}}
local o = n.Deal:with_namespace(O)
o.id = Deal.id
o.vip = Deal.vip.id
o.vip_name = Deal.vip.name
return o
