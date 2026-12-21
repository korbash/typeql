
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

user.caption = user.tier:eq("gold")
bot.caption = bot.power
local label = ref:with_namespace(s).caption
local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
out.j = tq.tuple(label, deal.id.key[1])
out.o = tq.tuple{r = label, n = tq.tuple(label, deal.isu)}
return out
