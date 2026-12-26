
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")
-- A second function on User under the same visible name.
local rival = tq.use("rival")
User:with_namespace(rival).name = "rival"

local lr = ref:lag{partition_by = deal.isu, order_by = deal.id.key[1]}
local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
out.isu = lr:is(User)
out.isb = lr:is(Bot)
out.n = lr.name
return out
