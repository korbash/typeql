local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = require("w2")(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")
local out = Deal:with_namespace(O)
out.id = deal.id
out.c1 = user.id:inverse(deal.aid + 1):is(nil)
out.c2 = user.id:inverse(deal.aid + 2):is(nil)
out.c3 = user.id:inverse(deal.aid + 3):is(nil)
out.c4 = user.id:inverse(deal.aid + 4):is(nil)
out.c5 = user.id:inverse(deal.aid + 5):is(nil)
out.c6 = user.id:inverse(deal.aid + 6):is(nil)
out.c7 = user.id:inverse(deal.aid + 7):is(nil)
out.c8 = user.id:inverse(deal.aid + 8):is(nil)
out.c9 = user.id:inverse(deal.aid + 9):is(nil)
out.c10 = user.id:inverse(deal.aid + 10):is(nil)
return out
