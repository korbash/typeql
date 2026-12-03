local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
local tot = tq.tuple(Deal:count(), deal.amt:sum())
local out = tq.Unit:with_namespace(O)
out.t = tot
out.t2 = tq.tuple{n = Deal:count(), avg = deal.amt:avg(), mx = deal.tag:max(), u = tq.unit}
return out
