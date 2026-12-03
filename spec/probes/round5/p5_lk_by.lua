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

local key = tq.tuple(user.id:inverse(deal.aid), deal.isu)
local I = key:image{"u", "i"}
I.n = Deal:count{by = key}
I.sm = deal.amt:sum{by = key}
I.nm = I.u:with_namespace(s).name
return I
