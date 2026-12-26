
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
local v = deal.isu:choose(user.id.key[1]:inverse(deal.aid), deal.aid)
local key = tq.tuple{v = v, t = deal.tag}
local I = key:image()
I.n = Deal:count{by = key}
I.d = I.v
return I
