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
-- Two sets with a column AMOUNT of one name and type in their tables: the
-- expressions are the same, each reads its own table.
Deal:require_storage{from = {w.DEALS}}
n.Tag = tq.dimension{key = tq.Integer}
local Tag = n.Tag:with_namespace(n)

Tag:declare("amount", tq.Number)
local g = n.Tag:materialized_as{database = "fixture", table = "RB_TAGS"}
local grow = g:row{AMOUNT = tq.Number | nil}
g.ID = Tag.id.key[1]
g[grow.AMOUNT:coalesce(0)] = Tag.amount
w.TAGS = g
Tag:require_storage{from = {w.TAGS}}
local o = n.Tag:with_namespace(O)
o.identifier = Tag.id.key[1]
o.amount = Tag.amount
o.deals = Deal.amount:sum{by = Deal.buyer.id.key[1]}:at(Tag.id.key[1])
return o
