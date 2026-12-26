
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
out.c1 = user.id.key[1]:inverse(deal.aid + 1):with_namespace(s).name
out.c2 = user.id.key[1]:inverse(deal.aid + 2):with_namespace(s).name
out.c3 = user.id.key[1]:inverse(deal.aid + 3):with_namespace(s).name
out.c4 = user.id.key[1]:inverse(deal.aid + 4):with_namespace(s).name
out.c5 = user.id.key[1]:inverse(deal.aid + 5):with_namespace(s).name
out.c6 = user.id.key[1]:inverse(deal.aid + 6):with_namespace(s).name
out.c7 = user.id.key[1]:inverse(deal.aid + 7):with_namespace(s).name
out.c8 = user.id.key[1]:inverse(deal.aid + 8):with_namespace(s).name
out.c9 = user.id.key[1]:inverse(deal.aid + 9):with_namespace(s).name
out.c10 = user.id.key[1]:inverse(deal.aid + 10):with_namespace(s).name
out.c11 = user.id.key[1]:inverse(deal.aid + 11):with_namespace(s).name
out.c12 = user.id.key[1]:inverse(deal.aid + 12):with_namespace(s).name
out.c13 = user.id.key[1]:inverse(deal.aid + 13):with_namespace(s).name
out.c14 = user.id.key[1]:inverse(deal.aid + 14):with_namespace(s).name
out.c15 = user.id.key[1]:inverse(deal.aid + 15):with_namespace(s).name
out.c16 = user.id.key[1]:inverse(deal.aid + 16):with_namespace(s).name
out.c17 = user.id.key[1]:inverse(deal.aid + 17):with_namespace(s).name
out.c18 = user.id.key[1]:inverse(deal.aid + 18):with_namespace(s).name
out.c19 = user.id.key[1]:inverse(deal.aid + 19):with_namespace(s).name
out.c20 = user.id.key[1]:inverse(deal.aid + 20):with_namespace(s).name
out.c21 = user.id.key[1]:inverse(deal.aid + 21):with_namespace(s).name
out.c22 = user.id.key[1]:inverse(deal.aid + 22):with_namespace(s).name
out.c23 = user.id.key[1]:inverse(deal.aid + 23):with_namespace(s).name
out.c24 = user.id.key[1]:inverse(deal.aid + 24):with_namespace(s).name
out.c25 = user.id.key[1]:inverse(deal.aid + 25):with_namespace(s).name
out.c26 = user.id.key[1]:inverse(deal.aid + 26):with_namespace(s).name
out.c27 = user.id.key[1]:inverse(deal.aid + 27):with_namespace(s).name
out.c28 = user.id.key[1]:inverse(deal.aid + 28):with_namespace(s).name
out.c29 = user.id.key[1]:inverse(deal.aid + 29):with_namespace(s).name
out.c30 = user.id.key[1]:inverse(deal.aid + 30):with_namespace(s).name
return out
