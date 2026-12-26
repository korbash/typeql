local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
-- `name` is declared separately on the independent roots User and Bot.
-- On their union it is one function: each fact reads its own branch.
local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
out.plain = ref.name
out.qualified = ref:with_namespace(s).name
return out
