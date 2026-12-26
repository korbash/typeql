
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
local L = deal.amt:lag{order_by = deal.id.key[1]}
local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
out.t = L:top{by = deal.amt, limit = 2}
return out
