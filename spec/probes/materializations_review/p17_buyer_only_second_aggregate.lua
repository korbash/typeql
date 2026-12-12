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
local a = n.Deal:materialized_as{database = "fixture", table = "MR_DEALS"}
a.ID = Deal.id
a.AMOUNT = Deal.amount
w.A_DEALS = a
local b = n.Deal:materialized_as{database = "fixture", table = "MR_DEALS"}
b.ID = Deal.id
b.BUYER_UID = Deal.buyer.uid
w.B_DEALS = b
Deal:require_storage{from = {w.A_DEALS, w.B_DEALS}}
local o = n.User:with_namespace(O)
o.uid = User.uid
o.total = Deal.amount:sum{by = Deal.buyer}:at(n.User)
o.deals = n.Deal:count{by = Deal.buyer}:at(n.User)
return o
