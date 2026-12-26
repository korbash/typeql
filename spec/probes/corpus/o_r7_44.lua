
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
local never = Deal:case{{deal.day:is(99), deal.id.key[1]:literal('2024-05-01', tq.Day)}}
local key = tq.tuple{a = never, t = deal.tag}
local I = key:image()
I.n = Deal:count{by = key}
return I
