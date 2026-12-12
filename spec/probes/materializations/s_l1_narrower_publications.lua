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
local u = n.User:materialized_as{database = "fixture", table = "MS_USERS"}
u.ID = User.id
u.COUNTRY = User.country
User.score10 = User.id * 10
-- The same bodies published on Bot (users 2 and 4) are null outside it.
Bot.total = Deal.amount:sum{by = Deal.buyer}
Bot.score = User.id * 10
u.BOT = User.bot
u.LIFETIME = User.lifetime
u.SCORE10 = User.score10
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
-- USERS stores lifetime and score10 for every user. total and score are
-- other cells: total is grouped (bots only), score reads SCORE10 where
-- the user is a bot and is null elsewhere.
local o = n.User:with_namespace(O)
o.id = User.id
o.lifetime = User.lifetime
o.total = User.total
o.score10 = User.score10
o.score = User.score
return o
