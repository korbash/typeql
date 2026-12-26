local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.User = tq.dimension{key = tq.Integer}
local User = n.User:with_namespace(n)

User:declare("country", tq.String | nil)
n.Deal = tq.dimension{key = tq.Integer}
local Deal = n.Deal:with_namespace(n)

Deal:declare("buyer", n.User | nil)
Deal:declare("amount", tq.Number)
Deal:declare("note", tq.String | nil)
local u = n.User:materialized_as{database = "fixture", table = "MR_USERS"}
u.ID = User.id.key[1]
u.UID = tq.unused
u.COUNTRY = User.country
w.USERS = u
User:require_storage{from = {w.USERS}}
local d = n.Deal:materialized_as{database = "fixture", table = "MR_DEALS"}
d.ID = Deal.id.key[1]
d.BUYER_ID = Deal.buyer.id.key[1]
d.AMOUNT = Deal.amount
d.NOTE = Deal.note
w.DEALS = d
local x = n.Deal:materialized_as{database = "fixture", table = "MR_DEALS_CODES"}
x.ID = Deal.id.key[1]
x.CODE = tq.unused
x.NOTE = Deal.note
w.A_EXTRA = x
-- A_EXTRA stores note, which the query does not read; it is first by name.
Deal:require_storage{from = {w.DEALS, w.A_EXTRA}}
local o = n.User:with_namespace(O)
o.identifier = User.id.key[1]
o.total = Deal.amount:sum{by = Deal.buyer}:at(n.User)
local big = n.Deal:filter(Deal.amount:gt(15)):with_namespace(n)
o.big = n.Deal:filter(Deal.amount:gt(15)):count{by = big.buyer}:at(n.User)
return o
