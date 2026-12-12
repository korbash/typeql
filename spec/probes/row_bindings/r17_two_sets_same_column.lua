local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.User = tq.dimension()
local User = n.User:with_namespace(n)
User:declare("id", tq.Integer, {inverse = true})
n.Deal = tq.dimension()
local Deal = n.Deal:with_namespace(n)
Deal:declare("id", tq.Integer, {inverse = true})
Deal:declare("buyer", n.User)
Deal:declare("amount", tq.Number)
Deal:declare("channel", tq.String | nil)
local u = n.User:materialized_as{database = "fixture", table = "RB_USERS"}
u.ID = User.id
w.USERS = u
User:require_storage{from = {w.USERS}}
local t = n.Deal:materialized_as{database = "fixture", table = "RB_DEALS"}
local row = t:row{AMOUNT = tq.Number | nil, CHANNEL = tq.String | nil, IS_WAP = tq.Bool, Q = tq.Number | nil}
t.ID = Deal.id
t.BUYER = Deal.buyer.id
t[row.AMOUNT:coalesce(0)] = Deal.amount
t[n.Deal:case{{row.IS_WAP, "wap"}, {row.CHANNEL:is(""), nil}, default = row.CHANNEL:lower()}] = Deal.channel
w.DEALS = t
-- Two sets with a column AMOUNT of one name and type in their tables: the
-- expressions are the same, each reads its own table.
Deal:require_storage{from = {w.DEALS}}
n.Tag = tq.dimension()
local Tag = n.Tag:with_namespace(n)
Tag:declare("id", tq.Integer, {inverse = true})
Tag:declare("amount", tq.Number)
local g = n.Tag:materialized_as{database = "fixture", table = "RB_TAGS"}
local grow = g:row{AMOUNT = tq.Number | nil}
g.ID = Tag.id
g[grow.AMOUNT:coalesce(0)] = Tag.amount
w.TAGS = g
Tag:require_storage{from = {w.TAGS}}
local o = n.Tag:with_namespace(O)
o.id = Tag.id
o.amount = Tag.amount
o.deals = Deal.amount:sum{by = Deal.buyer.id}:at(Tag.id)
return o
