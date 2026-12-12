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
-- A fact of Deal found from another set by its key: the lookup reads the
-- table that lists the deals; the bonus comes from the optional table.
Deal:declare("bonus", tq.Number)
local b = n.Deal:materialized_as{database = "fixture", table = "RB_OPT", optional = true}
local brow = b:row{B = tq.Number}
b.ID = Deal.id
b[brow.B:coalesce(0)] = Deal.bonus
w.OPT = b
Deal:require_storage{from = {w.DEALS, w.OPT}}
n.Tag = tq.dimension()
local Tag = n.Tag:with_namespace(n)
Tag:declare("id", tq.Integer, {inverse = true})
local g = n.Tag:materialized_as{database = "fixture", table = "RB_TAGS"}
g.ID = Tag.id
w.TAGS = g
Tag:require_storage{from = {w.TAGS}}
local deal = Deal.id:inverse(Tag.id):with_namespace(n)
local o = n.Tag:with_namespace(O)
o.id = Tag.id
o.bonus = deal.bonus
return o
