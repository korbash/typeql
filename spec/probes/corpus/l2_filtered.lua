
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

s.Gold = User:filter(user.tier:eq("gold"))
local r = s.Gold:with_namespace(s).id.key[1]:inverse(deal.aid)
local out = tq.Unit:with_namespace(O)
out.c = r:count()
out.g = Deal:count{by = r}:count()
out.m = Deal:filter(r:is(nil)):count()
out.i = s.Gold:count()
return out
