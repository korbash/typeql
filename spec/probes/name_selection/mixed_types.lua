local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
-- Two namespaces define `code` on disjoint roots with different types.
-- Both are visible here, so the read is one function of the union type.
-- The expected rows check which value each fact gets. How a column of a
-- mixed type such as Integer | String is displayed is not decided: the
-- strings below record the present behaviour and are not a rule.
local left = tq.use("left")
local right = tq.use("right")
User:with_namespace(left).code = user.score
Bot:with_namespace(right).code = bot.name
local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
out.code = ref.code
return out
