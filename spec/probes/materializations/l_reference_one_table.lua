local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.User = tq.dimension{key = tq.Integer}
local User = n.User:with_namespace(n)

User:declare("name", tq.String | nil)
n.Deal = tq.dimension{key = tq.Integer}
local Deal = n.Deal:with_namespace(n)

Deal:declare("buyer", n.User | nil)
Deal:declare("amount", tq.Number)
local m = n.User:materialized_as{database = "fixture", table = "MZ_USER_NAMES", max_lag = tq.minutes(15)}
m.ID = User.id.key[1]
m.NAME = User.name
w.USER_NAMES = m
local d = n.Deal:materialized_as{database = "fixture", table = "MZ_DEALS", max_lag = tq.hours(1)}
d.ID = Deal.id.key[1]
d.BUYER_ID = Deal.buyer.id.key[1]
d.AMOUNT = Deal.amount
w.DEALS = d
-- The buyer is recovered through the published User table without a separate requirement.
Deal:require_storage{max_lag = tq.minutes(60)}
local o = n.Deal:with_namespace(O)
o.identifier = Deal.id.key[1]
o.name = Deal.buyer.name
return o
