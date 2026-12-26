local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
-- The union itself is the receiver, not a reference into it: every fact
-- reads the definition of its own root.
s.Both = User | Bot
local out = s.Both:with_namespace(O)
out.n = s.Both.name
out.i = s.Both.identifier
return out
