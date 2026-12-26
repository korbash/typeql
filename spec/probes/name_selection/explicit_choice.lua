local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
-- The same two definitions as in two_namespaces. Importing both is not an
-- error: a qualified read names its function, and a receiver narrowed to
-- Bot has one applicable definition.
local rival = tq.use("rival")
User:with_namespace(rival).name = "rival"
local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
out.own = ref:with_namespace(s).name
out.other = ref:with_namespace(rival).name
out.bot = Deal:case{{ref:is(Bot), ref}}.name
return out
