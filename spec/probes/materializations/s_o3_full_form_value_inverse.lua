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
Deal:declare("live", tq.Integer)
local f = n.Deal:materialized_as{database = "fixture", table = "MS_FORMS"}
local row = f:row{A20 = tq.Number}
f.ID = Deal.id
f.LIVE = Deal.live
f.COUNTRY = Deal.buyer.country
f[row.A20 / 10] = (Deal.amount * 2):with_inverse(function(v) return v / 2 end)
f:with_inverse(function(r) return r:filter(r.LIVE:eq(1)) end)
w.FORMS = f
Deal:require_storage{from = {w.DEALS, w.FORMS}}
-- A full form with an attached inverse: the row expression A20 / 10 is the
-- value of amount * 2 and is read; the ghost row is no fact.
local o = n.Deal:with_namespace(O)
o.id = Deal.id
o.country = Deal.buyer.country
o.double = Deal.amount * 2
return o
