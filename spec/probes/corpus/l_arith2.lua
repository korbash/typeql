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

local r = user.id:inverse(deal.aid * 2 - deal.aid)
local out = tq.Unit:with_namespace(O)
out.c = r:count()
out.u = r:uniq()
out.g = Deal:count{by = r}:count()
out.m = Deal:filter(r:is(nil)):count()
out.p = Deal:filter(r:is_not(nil)):count()
return out
