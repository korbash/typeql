
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
O.Gold = User:filter(user.tier:eq("gold"))
local g = O.Gold:with_namespace(s)
local k = g.id.key[1]:inverse(deal.aid)
local I = k:image()
I.n = Deal:count{by = k}
return I
