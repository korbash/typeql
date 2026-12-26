local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
-- A definition on a subset gets no priority over the one on the whole
-- root, and full coverage gets none over the subset: both reads are ambiguous.
local rival = tq.use("rival")
s.Gold = User:filter(user.tier:eq("gold"))
s.Gold:with_namespace(rival).name = "gold"
local out = User:with_namespace(O)
out.identifier = user.id.key[1]
out.wide = User.name
s.Gold:with_namespace(O).narrow = s.Gold.name
return out
