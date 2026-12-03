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

local parts = {}
for i = 1, 100 do parts[i] = Deal:filter(deal.id:eq(i)) end
local u = parts[1]
for i = 2, 100 do u = u | parts[i] end
s.U = u
local out = s.U:with_namespace(O)
out.id = deal.id
out.amt = deal.amt
return out
