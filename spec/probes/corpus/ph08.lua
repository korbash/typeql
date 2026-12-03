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

s.Ghost = tq.dimension()
local gh = s.Ghost:with_namespace(s)
gh:declare("id", tq.Integer, {inverse = true})
gh:declare("label", tq.String)

s.Ghost._value = gh.label
local out = Deal:with_namespace(O)
out.id = deal.id
out.t = tq.tuple(gh.id:inverse(deal.aid), deal.id)
return out
