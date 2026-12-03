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

s.F = Deal:filter((deal.amt - deal.amt:lag{order_by = deal.id}):lt(0))
local fv = s.F:with_namespace(s)
local out = tq.Unit:with_namespace(O)
out.c = s.F:count()
out.g = s.F:count{by = fv.tag}:count()
out.m = fv.amt:min()
return out
