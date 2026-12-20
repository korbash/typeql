local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.User = tq.dimension{key = tq.Integer}
local User = n.User:with_namespace(n)

User:declare("country", tq.String | nil)
User:declare("name", tq.String | nil)
n.Deal = tq.dimension{key = tq.Integer}
local Deal = n.Deal:with_namespace(n)

Deal:declare("buyer", n.User | nil)
Deal:declare("amount", tq.Number)
local u = n.User:materialized_as{database = "fixture", table = "MZ_USERS"}
u.ID = User.id.key[1]
u.COUNTRY = User.country
w.USERS = u
local m = n.User:materialized_as{database = "fixture", table = "MZ_USER_NAMES"}
m.ID = User.id.key[1]
m.NAME = User.name
w.USER_NAMES = m
-- The buyer is shown by its _value, the name, stored only in USER_NAMES:
-- the display formula is demand on User, so USER_NAMES alone is read.
User:require_storage{from = {w.USERS, w.USER_NAMES}}
n.User._value = User.name
local d = n.Deal:materialized_as{database = "fixture", table = "MZ_DEALS"}
d.ID = Deal.id.key[1]
d.BUYER_ID = Deal.buyer.id.key[1]
d.AMOUNT = Deal.amount
w.DEALS = d
Deal:require_storage{from = {w.DEALS}}
local o = n.Deal:with_namespace(O)
o.identifier = Deal.id.key[1]
o.buyer = Deal.buyer
return o
