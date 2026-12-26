local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.User = tq.dimension{key = tq.Integer}
local User = n.User:with_namespace(n)
User.identifier = User.id.key[1]
User:declare("country", tq.String | nil)
n.Deal = tq.dimension{key = tq.Integer}
local Deal = n.Deal:with_namespace(n)
Deal.identifier = Deal.id.key[1]
Deal:declare("buyer", n.User | nil)
Deal:declare("amount", tq.Number)
Deal:declare("note", tq.String | nil)
local u = n.User:materialized_as{database = "fixture", table = "MZ_USERS"}
u.ID = User.id.key[1]
u.COUNTRY = User.country
w.USERS = u
User:require_storage{from = {w.USERS}}
local d = n.Deal:materialized_as{database = "fixture", table = "MZ_DEALS"}
d.ID = Deal.id.key[1]
d.BUYER_ID = Deal.buyer.id.key[1]
d.AMOUNT = Deal.amount
w.DEALS = d
local x = n.Deal:materialized_as{database = "fixture", table = "MZ_DEALS_WIDE"}
x.ID = Deal.id.key[1]
x.AMOUNT = Deal.amount
x.NOTE = Deal.note
w.DEALS_WIDE = x
Deal:require_storage{from = {w.DEALS, w.DEALS_WIDE}}
n.Big = n.Deal:filter(Deal.amount:gt(25))
local a = n.Big:materialized_as{database = "fixture", table = "MZ_DEALS"}
a.ID = Deal.id.key[1]
a.BUYER_ID = tq.unused
a.AMOUNT = Deal.amount
a.PAID = tq.unused
a.NOTE = tq.unused
w.BIG_A = a
local b = n.Big:materialized_as{database = "fixture", table = "MZ_DEALS_WIDE"}
b.ID = Deal.id.key[1]
b.BUYER_ID = tq.unused
b.AMOUNT = Deal.amount
b.NOTE = Deal.note
w.BIG_B = b
-- Big has two tables (rows outside Big are dropped by the
-- condition derived from the stored amount): BIG_B covers note alone.
n.Big:with_namespace(n:only{"identifier", "amount", "note"}):require_storage{from = {w.BIG_A, w.BIG_B}}
local o = n.Big:with_namespace(O)
o.identifier = Deal.id.key[1]
o.note = Deal.note
return o
