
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
out.c1 = user.id.key[1]:inverse(deal.aid + (1 % 2)):with_namespace(s).name
out.c2 = user.id.key[1]:inverse(deal.aid + (2 % 2)):with_namespace(s).name
out.c3 = user.id.key[1]:inverse(deal.aid + (3 % 2)):with_namespace(s).name
out.c4 = user.id.key[1]:inverse(deal.aid + (4 % 2)):with_namespace(s).name
out.c5 = user.id.key[1]:inverse(deal.aid + (5 % 2)):with_namespace(s).name
out.c6 = user.id.key[1]:inverse(deal.aid + (6 % 2)):with_namespace(s).name
out.c7 = user.id.key[1]:inverse(deal.aid + (7 % 2)):with_namespace(s).name
out.c8 = user.id.key[1]:inverse(deal.aid + (8 % 2)):with_namespace(s).name
out.c9 = user.id.key[1]:inverse(deal.aid + (9 % 2)):with_namespace(s).name
out.c10 = user.id.key[1]:inverse(deal.aid + (10 % 2)):with_namespace(s).name
out.c11 = user.id.key[1]:inverse(deal.aid + (11 % 2)):with_namespace(s).name
out.c12 = user.id.key[1]:inverse(deal.aid + (12 % 2)):with_namespace(s).name
out.c13 = user.id.key[1]:inverse(deal.aid + (13 % 2)):with_namespace(s).name
out.c14 = user.id.key[1]:inverse(deal.aid + (14 % 2)):with_namespace(s).name
out.c15 = user.id.key[1]:inverse(deal.aid + (15 % 2)):with_namespace(s).name
out.c16 = user.id.key[1]:inverse(deal.aid + (16 % 2)):with_namespace(s).name
out.c17 = user.id.key[1]:inverse(deal.aid + (17 % 2)):with_namespace(s).name
out.c18 = user.id.key[1]:inverse(deal.aid + (18 % 2)):with_namespace(s).name
out.c19 = user.id.key[1]:inverse(deal.aid + (19 % 2)):with_namespace(s).name
out.c20 = user.id.key[1]:inverse(deal.aid + (20 % 2)):with_namespace(s).name
return out
