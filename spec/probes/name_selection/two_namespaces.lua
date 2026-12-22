local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
-- Two different functions on User are visible under one name. Neither
-- import order nor the namespace of the receiver picks one.
local rival = tq.use("rival")
User:with_namespace(rival).name = "rival"
local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
out.n = ref.name
return out
