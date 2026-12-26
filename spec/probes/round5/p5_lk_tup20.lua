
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
out.c001 = tq.tuple(tq.tuple(user.id.key[1]:inverse(deal.aid + 1), user.id.key[1]:inverse(deal.aid + 1):with_namespace(s).name), deal.id.key[1])
out.c002 = tq.tuple(tq.tuple(user.id.key[1]:inverse(deal.aid + 2), user.id.key[1]:inverse(deal.aid + 2):with_namespace(s).name), deal.id.key[1])
out.c003 = tq.tuple(tq.tuple(user.id.key[1]:inverse(deal.aid + 3), user.id.key[1]:inverse(deal.aid + 3):with_namespace(s).name), deal.id.key[1])
out.c004 = tq.tuple(tq.tuple(user.id.key[1]:inverse(deal.aid + 4), user.id.key[1]:inverse(deal.aid + 4):with_namespace(s).name), deal.id.key[1])
out.c005 = tq.tuple(tq.tuple(user.id.key[1]:inverse(deal.aid + 5), user.id.key[1]:inverse(deal.aid + 5):with_namespace(s).name), deal.id.key[1])
out.c006 = tq.tuple(tq.tuple(user.id.key[1]:inverse(deal.aid + 6), user.id.key[1]:inverse(deal.aid + 6):with_namespace(s).name), deal.id.key[1])
out.c007 = tq.tuple(tq.tuple(user.id.key[1]:inverse(deal.aid + 7), user.id.key[1]:inverse(deal.aid + 7):with_namespace(s).name), deal.id.key[1])
out.c008 = tq.tuple(tq.tuple(user.id.key[1]:inverse(deal.aid + 8), user.id.key[1]:inverse(deal.aid + 8):with_namespace(s).name), deal.id.key[1])
out.c009 = tq.tuple(tq.tuple(user.id.key[1]:inverse(deal.aid + 9), user.id.key[1]:inverse(deal.aid + 9):with_namespace(s).name), deal.id.key[1])
out.c010 = tq.tuple(tq.tuple(user.id.key[1]:inverse(deal.aid + 10), user.id.key[1]:inverse(deal.aid + 10):with_namespace(s).name), deal.id.key[1])
out.c011 = tq.tuple(tq.tuple(user.id.key[1]:inverse(deal.aid + 11), user.id.key[1]:inverse(deal.aid + 11):with_namespace(s).name), deal.id.key[1])
out.c012 = tq.tuple(tq.tuple(user.id.key[1]:inverse(deal.aid + 12), user.id.key[1]:inverse(deal.aid + 12):with_namespace(s).name), deal.id.key[1])
out.c013 = tq.tuple(tq.tuple(user.id.key[1]:inverse(deal.aid + 13), user.id.key[1]:inverse(deal.aid + 13):with_namespace(s).name), deal.id.key[1])
out.c014 = tq.tuple(tq.tuple(user.id.key[1]:inverse(deal.aid + 14), user.id.key[1]:inverse(deal.aid + 14):with_namespace(s).name), deal.id.key[1])
out.c015 = tq.tuple(tq.tuple(user.id.key[1]:inverse(deal.aid + 15), user.id.key[1]:inverse(deal.aid + 15):with_namespace(s).name), deal.id.key[1])
out.c016 = tq.tuple(tq.tuple(user.id.key[1]:inverse(deal.aid + 16), user.id.key[1]:inverse(deal.aid + 16):with_namespace(s).name), deal.id.key[1])
out.c017 = tq.tuple(tq.tuple(user.id.key[1]:inverse(deal.aid + 17), user.id.key[1]:inverse(deal.aid + 17):with_namespace(s).name), deal.id.key[1])
out.c018 = tq.tuple(tq.tuple(user.id.key[1]:inverse(deal.aid + 18), user.id.key[1]:inverse(deal.aid + 18):with_namespace(s).name), deal.id.key[1])
out.c019 = tq.tuple(tq.tuple(user.id.key[1]:inverse(deal.aid + 19), user.id.key[1]:inverse(deal.aid + 19):with_namespace(s).name), deal.id.key[1])
out.c020 = tq.tuple(tq.tuple(user.id.key[1]:inverse(deal.aid + 20), user.id.key[1]:inverse(deal.aid + 20):with_namespace(s).name), deal.id.key[1])
return out
