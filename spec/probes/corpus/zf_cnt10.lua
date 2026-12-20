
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
out.c1 = Deal:count{by = user.id.key[1]:inverse(deal.aid + 1)}:at(user.id.key[1]:inverse(deal.aid + 1))
out.c2 = Deal:count{by = user.id.key[1]:inverse(deal.aid + 2)}:at(user.id.key[1]:inverse(deal.aid + 2))
out.c3 = Deal:count{by = user.id.key[1]:inverse(deal.aid + 3)}:at(user.id.key[1]:inverse(deal.aid + 3))
out.c4 = Deal:count{by = user.id.key[1]:inverse(deal.aid + 4)}:at(user.id.key[1]:inverse(deal.aid + 4))
out.c5 = Deal:count{by = user.id.key[1]:inverse(deal.aid + 5)}:at(user.id.key[1]:inverse(deal.aid + 5))
out.c6 = Deal:count{by = user.id.key[1]:inverse(deal.aid + 6)}:at(user.id.key[1]:inverse(deal.aid + 6))
out.c7 = Deal:count{by = user.id.key[1]:inverse(deal.aid + 7)}:at(user.id.key[1]:inverse(deal.aid + 7))
out.c8 = Deal:count{by = user.id.key[1]:inverse(deal.aid + 8)}:at(user.id.key[1]:inverse(deal.aid + 8))
out.c9 = Deal:count{by = user.id.key[1]:inverse(deal.aid + 9)}:at(user.id.key[1]:inverse(deal.aid + 9))
out.c10 = Deal:count{by = user.id.key[1]:inverse(deal.aid + 10)}:at(user.id.key[1]:inverse(deal.aid + 10))
return out
