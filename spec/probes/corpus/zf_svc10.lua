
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
out.c1 = svc.id.key[1]:inverse((deal.aid + 1):to_string()):with_namespace(s).name
out.c2 = svc.id.key[1]:inverse((deal.aid + 2):to_string()):with_namespace(s).name
out.c3 = svc.id.key[1]:inverse((deal.aid + 3):to_string()):with_namespace(s).name
out.c4 = svc.id.key[1]:inverse((deal.aid + 4):to_string()):with_namespace(s).name
out.c5 = svc.id.key[1]:inverse((deal.aid + 5):to_string()):with_namespace(s).name
out.c6 = svc.id.key[1]:inverse((deal.aid + 6):to_string()):with_namespace(s).name
out.c7 = svc.id.key[1]:inverse((deal.aid + 7):to_string()):with_namespace(s).name
out.c8 = svc.id.key[1]:inverse((deal.aid + 8):to_string()):with_namespace(s).name
out.c9 = svc.id.key[1]:inverse((deal.aid + 9):to_string()):with_namespace(s).name
out.c10 = svc.id.key[1]:inverse((deal.aid + 10):to_string()):with_namespace(s).name
return out
