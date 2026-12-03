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

local w = deal.amt:lag{order_by = deal.id}:sum{by = deal.tag}:at(deal.tag)
local t = deal.tag:top{by = w, limit = 2, other = "O"}
local I = t:image{"tag"}
I.n = Deal:count{by = t}
return I
