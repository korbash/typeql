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
out.c00 = Deal:case{{deal.isu, tq.tuple{u = user.id:inverse(deal.aid + 0):with_namespace(s).name, b = bot.id:inverse(deal.aid):with_namespace(s).name}}}
out.c01 = Deal:case{{deal.isu, tq.tuple{u = user.id:inverse(deal.aid + 1):with_namespace(s).name, b = bot.id:inverse(deal.aid):with_namespace(s).name}}}
out.c02 = Deal:case{{deal.isu, tq.tuple{u = user.id:inverse(deal.aid + 2):with_namespace(s).name, b = bot.id:inverse(deal.aid):with_namespace(s).name}}}
out.c03 = Deal:case{{deal.isu, tq.tuple{u = user.id:inverse(deal.aid + 3):with_namespace(s).name, b = bot.id:inverse(deal.aid):with_namespace(s).name}}}
out.c04 = Deal:case{{deal.isu, tq.tuple{u = user.id:inverse(deal.aid + 4):with_namespace(s).name, b = bot.id:inverse(deal.aid):with_namespace(s).name}}}
out.c05 = Deal:case{{deal.isu, tq.tuple{u = user.id:inverse(deal.aid + 5):with_namespace(s).name, b = bot.id:inverse(deal.aid):with_namespace(s).name}}}
out.c06 = Deal:case{{deal.isu, tq.tuple{u = user.id:inverse(deal.aid + 6):with_namespace(s).name, b = bot.id:inverse(deal.aid):with_namespace(s).name}}}
out.c07 = Deal:case{{deal.isu, tq.tuple{u = user.id:inverse(deal.aid + 7):with_namespace(s).name, b = bot.id:inverse(deal.aid):with_namespace(s).name}}}
out.c08 = Deal:case{{deal.isu, tq.tuple{u = user.id:inverse(deal.aid + 8):with_namespace(s).name, b = bot.id:inverse(deal.aid):with_namespace(s).name}}}
out.c09 = Deal:case{{deal.isu, tq.tuple{u = user.id:inverse(deal.aid + 9):with_namespace(s).name, b = bot.id:inverse(deal.aid):with_namespace(s).name}}}
out.c10 = Deal:case{{deal.isu, tq.tuple{u = user.id:inverse(deal.aid + 10):with_namespace(s).name, b = bot.id:inverse(deal.aid):with_namespace(s).name}}}
out.c11 = Deal:case{{deal.isu, tq.tuple{u = user.id:inverse(deal.aid + 11):with_namespace(s).name, b = bot.id:inverse(deal.aid):with_namespace(s).name}}}
return out
