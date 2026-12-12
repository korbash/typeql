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
Deal:declare("qty", tq.Integer)
Deal:declare("paid", tq.Bool)
User:declare("bot", tq.Bool)
n.Bot = n.User:filter(User.bot)
local Bot = n.Bot:with_namespace(n)
User.lifetime = Deal.amount:sum{by = Deal.buyer}
Bot.total = Deal.amount:sum{by = Deal.buyer}
local u = n.User:materialized_as{database = "fixture", table = "MS_USERS"}
u.ID = User.id
u.COUNTRY = User.country
u.BOT = User.bot
-- The column stores the publication on Bot, null for users 1 and 3.
u.BOT_TOTAL = User.total
w.USERS = u
User:require_storage{from = {w.USERS}}
local d = n.Deal:materialized_as{database = "fixture", table = "MS_DEALS"}
d.ID = Deal.id
d.BUYER_ID = Deal.buyer.id
d.AMOUNT = Deal.amount
d.QTY = Deal.qty
d.PAID = Deal.paid
w.DEALS = d
Deal:require_storage{from = {w.DEALS}}
-- lifetime is not that cell: it is grouped; total reads BOT_TOTAL.
local o = n.User:with_namespace(O)
o.id = User.id
o.lifetime = User.lifetime
o.total = User.total
return o
