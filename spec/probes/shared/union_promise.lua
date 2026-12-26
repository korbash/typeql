-- Two selections of one carrier that overlap, each with a metric of its
-- own, and a deal that refers to their facts in several ways.
local s = tq.namespace("union_promise")
local dwh = tq.namespace("union_promise_storage")
tq.use(s)
tq.set_default_namespace(s)
s.User = tq.dimension{key = tq.Integer}
local User = s.User
User:declare("country", tq.String)
User:declare("rate", tq.Integer)
User:declare("vip", tq.Bool)
local u = tq.catalog{schema = User, rows = {
  {ID = 1, COUNTRY = "DE", RATE = 10, VIP = true},
  {ID = 2, COUNTRY = "DE", RATE = 20, VIP = false},
  {ID = 3, COUNTRY = "IT", RATE = 30, VIP = true},
  {ID = 4, COUNTRY = "IT", RATE = 40, VIP = false}}}
u.ID = User.id.key[1]
u.COUNTRY = User.country
u.RATE = User.rate
u.VIP = User.vip
dwh.USERS = u
s.German = User:filter(User.country:eq("DE"))
s.German.tax = User.rate * 2
s.Vip = User:filter(User.vip)
s.Vip.bonus = User.rate + 1
s.Bot = tq.dimension{key = tq.Integer}
local Bot = s.Bot
Bot:declare("name", tq.String)
local b = tq.catalog{schema = Bot, rows = {{ID = 1, NAME = "b1"}}}
b.ID = Bot.id.key[1]
b.NAME = Bot.name
dwh.BOTS = b

s.Deal = tq.dimension{key = tq.Integer}
local Deal = s.Deal
Deal:declare("who", User | nil)
Deal:declare("bot", Bot | nil)
Deal:declare("both", (s.German & s.Vip) | nil)
Deal:declare("either", s.German | s.Vip | nil)
local t = tq.catalog{schema = Deal, rows = {
  {ID = 1, WHO = 1, BOTH = 1, EITHER = 1},
  {ID = 2, WHO = 2, EITHER = 2},
  {ID = 3, WHO = 3, EITHER = 3},
  {ID = 4, WHO = 4, BOT = 1},
  {ID = 5, BOT = 1}}}
t.ID = Deal.id.key[1]
t.WHO = Deal.who.id.key[1]
t.BOT = Deal.bot.id.key[1]
t.BOTH = Deal.both.id.key[1]
t.EITHER = Deal.either.id.key[1]
dwh.DEALS = t
