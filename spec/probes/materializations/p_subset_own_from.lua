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
Deal:declare("note", tq.String | nil)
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
local x = n.Deal:materialized_as{database = "fixture", table = "MZ_DEALS_WIDE"}
x.ID = Deal.id
x.AMOUNT = Deal.amount
x.NOTE = Deal.note
w.DEALS_WIDE = x
Deal:require_storage{from = {w.DEALS, w.DEALS_WIDE}}
n.Big = n.Deal:filter(Deal.amount:gt(25))
local a = n.Big:materialized_as{database = "fixture", table = "MZ_DEALS"}
a.ID = Deal.id
a.BUYER_ID = tq.unused
a.AMOUNT = Deal.amount
a.PAID = tq.unused
a.NOTE = tq.unused
w.BIG_A = a
local b = n.Big:materialized_as{database = "fixture", table = "MZ_DEALS_WIDE"}
b.ID = Deal.id
b.BUYER_ID = tq.unused
b.AMOUNT = Deal.amount
b.NOTE = Deal.note
w.BIG_B = b
-- Big has two tables (rows outside Big are dropped by the
-- condition derived from the stored amount): BIG_B covers note alone.
n.Big:with_namespace(n:only{"id", "amount", "note"}):require_storage{from = {w.BIG_A, w.BIG_B}}
local o = n.Big:with_namespace(O)
o.id = Deal.id
o.note = Deal.note
return o
