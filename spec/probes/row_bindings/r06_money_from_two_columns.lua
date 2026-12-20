local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.User = tq.dimension{key = tq.Integer}
local User = n.User:with_namespace(n)
User.identifier = User.id.key[1]
n.Deal = tq.dimension{key = tq.Integer}
local Deal = n.Deal:with_namespace(n)
Deal.identifier = Deal.id.key[1]
Deal:declare("buyer", n.User)
Deal:declare("amount", tq.Number)
Deal:declare("channel", tq.String | nil)
local u = n.User:materialized_as{database = "fixture", table = "RB_USERS"}
u.ID = User.id.key[1]
w.USERS = u
User:require_storage{from = {w.USERS}}
-- A value of two columns, absent as a whole when either column is NULL.
Deal:declare("price", tq.product{amount = tq.Number, currency = tq.String} | nil)
local t = n.Deal:materialized_as{database = "fixture", table = "RB_DEALS"}
local row = t:row{PAMOUNT = tq.Number | nil, PCUR = tq.String | nil}
t.ID = Deal.id.key[1]
t.BUYER = Deal.buyer.id.key[1]
t[n.Deal:case{{row.PAMOUNT:is_not():and_(row.PCUR:is_not()), tq.tuple{amount = row.PAMOUNT, currency = row.PCUR}}}] = Deal.price
w.DEALS = t
Deal:with_namespace(n:only{"identifier", "buyer", "price"}):require_storage{from = {w.DEALS}}
local o = n.Deal:with_namespace(O)
o.identifier = Deal.id.key[1]
o.amount = Deal.price.amount
o.currency = Deal.price.currency
return o
