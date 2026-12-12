local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.User = tq.dimension()
local User = n.User:with_namespace(n)
User:declare("id", tq.Integer, {inverse = true})
User:declare("country", tq.String | nil)
n.Deal = tq.dimension()
local Deal = n.Deal:with_namespace(n)
Deal:declare("id", tq.Integer, {inverse = true})
Deal:declare("buyer", n.User | nil)
Deal:declare("amount", tq.Number)
Deal:declare("qty", tq.Integer)
Deal:declare("paid", tq.Bool)
local u = n.User:materialized_as{database = "fixture", table = "MS_USERS"}
u.ID = User.id
u.COUNTRY = User.country
w.USERS = u
User:require_storage{from = {w.USERS}}
local d = n.Deal:materialized_as{database = "fixture", table = "MS_DEALS"}
d.ID = Deal.id
d.BUYER_ID = Deal.buyer.id
d.AMOUNT = Deal.amount
d.QTY = Deal.qty
d.PAID = Deal.paid
w.DEALS = d
local p = n.Deal:materialized_as{database = "fixture", table = "MS_DEALS_OPT", optional = true}
p.ID = Deal.id
p.COUNTRY = Deal.buyer.country
w.DEALS_OPT = p
Deal:require_storage{from = {w.DEALS, w.DEALS_OPT}}
-- The buyer's country is stored in an optional table: deals 2 and 3 have
-- no row and read null, as the equation on a missing row says (their
-- buyer has no country, deal 3 has no buyer). No join with users.
local o = n.Deal:with_namespace(O)
o.id = Deal.id
o.country = Deal.buyer.country
return o
