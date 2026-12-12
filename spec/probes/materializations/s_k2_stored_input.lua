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
local total = Deal.amount * Deal.qty
local x = n.Deal:materialized_as{database = "fixture", table = "MS_DEALS_WIDE"}
x.ID = Deal.id
x.AMOUNT = Deal.amount
x.COUNTRY = Deal.buyer.country
x.TOTAL = total
w.DEALS_WIDE = x
local y = n.Deal:materialized_as{database = "fixture", table = "MS_DEALS_WIDE"}
y.ID = Deal.id
y.TOTAL2 = total + 1
w.DEALS_WIDE2 = y
Deal:require_storage{from = {w.DEALS, w.DEALS_WIDE, w.DEALS_WIDE2}}
-- total + 1 is stored in DEALS_WIDE2; its input total in DEALS_WIDE, which
-- the country needs anyway: DEALS_WIDE alone, total + 1 computed from TOTAL.
local o = n.Deal:with_namespace(O)
o.id = Deal.id
o.country = Deal.buyer.country
o.total2 = total + 1
return o
