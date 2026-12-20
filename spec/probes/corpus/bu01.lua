
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
for i = 1, 400 do out["c" .. i] = tq.tuple{a = deal.amt / i, b = deal.amt * i + 0.5, c = deal.tag, d = deal.isu, e = deal.day / 7, f = user.id.key[1]:inverse(deal.aid)} end
return out
