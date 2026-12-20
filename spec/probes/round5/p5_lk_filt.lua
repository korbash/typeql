
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

s.V = Deal:filter(deal.isu)
local vv = s.V:with_namespace(s)
local out = s.V:with_namespace(O)
out.identifier = vv.id.key[1]
out.n = user.id.key[1]:inverse(vv.aid):with_namespace(s).name
out.b = bot.id.key[1]:inverse(vv.aid):with_namespace(s).name
out.t = tq.tuple(user.id.key[1]:inverse(vv.aid), bot.id.key[1]:inverse(vv.aid))
return out
