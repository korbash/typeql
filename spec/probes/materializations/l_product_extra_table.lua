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
Deal:declare("paid", tq.Bool | nil)
local u = n.User:materialized_as{database = "fixture", table = "MZ_USERS"}
u.ID = User.id
u.COUNTRY = User.country
w.USERS = u
User:require_storage{from = {w.USERS}}
local d = n.Deal:materialized_as{database = "fixture", table = "MZ_DEALS"}
d.ID = Deal.id
d.BUYER_ID = Deal.buyer.id
d.AMOUNT = Deal.amount
w.DEALS = d
local e = n.Deal:materialized_as{database = "fixture", table = "MZ_DEALS_X"}
e.ID = Deal.id
e.PAID = Deal.paid
w.A_EXTRA = e
-- A_EXTRA is first by name and not needed by the product roles: no read of it.
Deal:require_storage{from = {w.A_EXTRA, w.DEALS}}
tq.set_default_namespace(n)
local pr = tq.product{d = n.Deal:filter(Deal.amount:gt(35)), u = n.User:filter(User.country:is_not(nil))}
local pd = pr.d:with_namespace(n)
local pu = pr.u:with_namespace(n)
O.Pairs = pr
local o = O.Pairs:with_namespace(O)
o.d = pd.id
o.amt = pd.amount
o.u = pu.id
return o
