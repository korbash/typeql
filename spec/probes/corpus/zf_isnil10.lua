
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")
local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
out.c1 = user.id.key[1]:inverse(deal.aid + 1):is(nil)
out.c2 = user.id.key[1]:inverse(deal.aid + 2):is(nil)
out.c3 = user.id.key[1]:inverse(deal.aid + 3):is(nil)
out.c4 = user.id.key[1]:inverse(deal.aid + 4):is(nil)
out.c5 = user.id.key[1]:inverse(deal.aid + 5):is(nil)
out.c6 = user.id.key[1]:inverse(deal.aid + 6):is(nil)
out.c7 = user.id.key[1]:inverse(deal.aid + 7):is(nil)
out.c8 = user.id.key[1]:inverse(deal.aid + 8):is(nil)
out.c9 = user.id.key[1]:inverse(deal.aid + 9):is(nil)
out.c10 = user.id.key[1]:inverse(deal.aid + 10):is(nil)
return out
