
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

user.caption = user.name
svc.caption = svc.lvl
local r2 = deal.isu:choose(user.id.key[1]:inverse(deal.aid), svc.id.key[1]:inverse(deal.aid:to_string()))
local caption = r2:with_namespace(s).caption
local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
out.j = tq.tuple(caption, deal.id.key[1])
out.r = caption
return out
