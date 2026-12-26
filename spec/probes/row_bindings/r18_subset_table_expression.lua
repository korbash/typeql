local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.User = tq.dimension{key = tq.Integer}
local User = n.User:with_namespace(n)

n.Deal = tq.dimension{key = tq.Integer}
local Deal = n.Deal:with_namespace(n)

Deal:declare("buyer", n.User)
Deal:declare("amount", tq.Number)
Deal:declare("channel", tq.String | nil)
local u = n.User:materialized_as{database = "fixture", table = "RB_USERS"}
u.ID = User.id.key[1]
w.USERS = u
User:require_storage{from = {w.USERS}}
local t = n.Deal:materialized_as{database = "fixture", table = "RB_DEALS"}
local row = t:row{AMOUNT = tq.Number | nil, CHANNEL = tq.String | nil, IS_WAP = tq.Bool, Q = tq.Number | nil}
t.ID = Deal.id.key[1]
t.BUYER = Deal.buyer.id.key[1]
t[row.AMOUNT:coalesce(0)] = Deal.amount
t[n.Deal:case{{row.IS_WAP, "wap"}, {row.CHANNEL:is(""), nil}, default = row.CHANNEL:lower()}] = Deal.channel
w.DEALS = t
-- A table over the subset D:filter(bonus:is_not(nil)) with an expression binding:
-- outside the subset the bonus is null, inside NULL of the column reads 0.
Deal:declare("bonus", tq.Number | nil)
n.Bonused = n.Deal:filter(Deal.bonus:is_not(nil))
local b = n.Bonused:materialized_as{database = "fixture", table = "RB_BONUS"}
local brow = b:row{B = tq.Number | nil}
b.ID = Deal.id.key[1]
b[brow.B:coalesce(0)] = Deal.bonus
w.BONUS = b
Deal:require_storage{from = {w.DEALS, w.BONUS}}
local o = n.Deal:with_namespace(O)
o.identifier = Deal.id.key[1]
o.bonus = Deal.bonus
return o
