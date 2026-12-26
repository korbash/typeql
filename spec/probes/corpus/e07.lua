
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
-- string "[1,2]" vs tuple (1,2) in union key: same display, different facts
local k = Deal:case{{deal.id.key[1]:eq(1), tq.tuple(1, 2)}, {deal.id.key[1]:eq(2), "[1,2]"}, {deal.id.key[1]:eq(3), tq.tuple(1, 2)}}
local I = k:image()
I.n = Deal:count{by = k}
return I
