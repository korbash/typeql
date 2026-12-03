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

local out = tq.Unit:with_namespace(O)
local l = deal.amt:lag{order_by = deal.id}
out.s = Deal:case{{l:gt(20), deal.amt}}:sum()
out.c = Deal:case{{l:gt(20), deal.amt}}:count()
out.a = l:coalesce(0):avg()
out.v = l:avg()
out.u = deal.tag:lag{order_by = deal.id}:uniq()
out.mn = l:min()
out.mx = l:max()
return out
