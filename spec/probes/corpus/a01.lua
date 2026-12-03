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

s.Gold = User:filter(user.tier:eq("gold"))
local gold = s.Gold:with_namespace(s)

local g = gold.id:inverse(deal.aid)
local out = Deal:with_namespace(O)
out.id = deal.id
out.g = g
out.gn = g:with_namespace(s).name
out.c = Deal:count{by = g}:at(g)
return out
