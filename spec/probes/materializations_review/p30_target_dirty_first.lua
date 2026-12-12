local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.User = tq.dimension()
local User = n.User:with_namespace(n)
User:declare("id", tq.Integer, {inverse = true})
User:declare("country", tq.String | nil)
User:declare("name", tq.String | nil)
User:declare("live", tq.Integer)
n.Deal = tq.dimension()
local Deal = n.Deal:with_namespace(n)
Deal:declare("id", tq.Integer, {inverse = true})
Deal:declare("buyer", n.User | nil)
Deal:declare("amount", tq.Number)
local d = n.Deal:materialized_as{database = "fixture", table = "MR_DEALS"}
d.ID = Deal.id
d.BUYER_ID = Deal.buyer.id
d.AMOUNT = Deal.amount
w.DEALS = d
Deal:require_storage{from = {w.DEALS}}
local a = n.User:materialized_as{database = "fixture", table = "MR_USERS_DIRTY"}
a.LIVE = User.live
a.ID = User.id
a.COUNTRY = User.country
a:with_inverse(function(r) return r:filter(r.LIVE:eq(1)) end)
w.A_UDIRTY = a
local m = n.User:materialized_as{database = "fixture", table = "MR_USER_NAMES"}
m.ID = User.id
m.NAME = User.name
w.USER_NAMES = m
User:require_storage{from = {w.A_UDIRTY, w.USER_NAMES}}
local o = n.Deal:with_namespace(O)
o.id = Deal.id
o.country = Deal.buyer.country
o.name = Deal.buyer.name
return o
