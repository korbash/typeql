
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

local m = tq.namespace("mg")
local gv = m.Ghost:with_namespace(m)
local r = gv.id.key[1]:inverse(deal.aid)
local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
out.l1 = r:with_namespace(m).label
out.l2 = gv.id.key[1]:inverse(deal.aid + 1):with_namespace(m).label
return out
