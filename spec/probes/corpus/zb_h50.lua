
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
out.c001 = tq.tuple(deal.amt, 1):lag{order_by = deal.id.key[1]}
out.c002 = tq.tuple(deal.amt, 2):lag{order_by = deal.id.key[1]}
out.c003 = tq.tuple(deal.amt, 3):lag{order_by = deal.id.key[1]}
out.c004 = tq.tuple(deal.amt, 4):lag{order_by = deal.id.key[1]}
out.c005 = tq.tuple(deal.amt, 5):lag{order_by = deal.id.key[1]}
out.c006 = tq.tuple(deal.amt, 6):lag{order_by = deal.id.key[1]}
out.c007 = tq.tuple(deal.amt, 7):lag{order_by = deal.id.key[1]}
out.c008 = tq.tuple(deal.amt, 8):lag{order_by = deal.id.key[1]}
out.c009 = tq.tuple(deal.amt, 9):lag{order_by = deal.id.key[1]}
out.c010 = tq.tuple(deal.amt, 10):lag{order_by = deal.id.key[1]}
out.c011 = tq.tuple(deal.amt, 11):lag{order_by = deal.id.key[1]}
out.c012 = tq.tuple(deal.amt, 12):lag{order_by = deal.id.key[1]}
out.c013 = tq.tuple(deal.amt, 13):lag{order_by = deal.id.key[1]}
out.c014 = tq.tuple(deal.amt, 14):lag{order_by = deal.id.key[1]}
out.c015 = tq.tuple(deal.amt, 15):lag{order_by = deal.id.key[1]}
out.c016 = tq.tuple(deal.amt, 16):lag{order_by = deal.id.key[1]}
out.c017 = tq.tuple(deal.amt, 17):lag{order_by = deal.id.key[1]}
out.c018 = tq.tuple(deal.amt, 18):lag{order_by = deal.id.key[1]}
out.c019 = tq.tuple(deal.amt, 19):lag{order_by = deal.id.key[1]}
out.c020 = tq.tuple(deal.amt, 20):lag{order_by = deal.id.key[1]}
out.c021 = tq.tuple(deal.amt, 21):lag{order_by = deal.id.key[1]}
out.c022 = tq.tuple(deal.amt, 22):lag{order_by = deal.id.key[1]}
out.c023 = tq.tuple(deal.amt, 23):lag{order_by = deal.id.key[1]}
out.c024 = tq.tuple(deal.amt, 24):lag{order_by = deal.id.key[1]}
out.c025 = tq.tuple(deal.amt, 25):lag{order_by = deal.id.key[1]}
out.c026 = tq.tuple(deal.amt, 26):lag{order_by = deal.id.key[1]}
out.c027 = tq.tuple(deal.amt, 27):lag{order_by = deal.id.key[1]}
out.c028 = tq.tuple(deal.amt, 28):lag{order_by = deal.id.key[1]}
out.c029 = tq.tuple(deal.amt, 29):lag{order_by = deal.id.key[1]}
out.c030 = tq.tuple(deal.amt, 30):lag{order_by = deal.id.key[1]}
out.c031 = tq.tuple(deal.amt, 31):lag{order_by = deal.id.key[1]}
out.c032 = tq.tuple(deal.amt, 32):lag{order_by = deal.id.key[1]}
out.c033 = tq.tuple(deal.amt, 33):lag{order_by = deal.id.key[1]}
out.c034 = tq.tuple(deal.amt, 34):lag{order_by = deal.id.key[1]}
out.c035 = tq.tuple(deal.amt, 35):lag{order_by = deal.id.key[1]}
out.c036 = tq.tuple(deal.amt, 36):lag{order_by = deal.id.key[1]}
out.c037 = tq.tuple(deal.amt, 37):lag{order_by = deal.id.key[1]}
out.c038 = tq.tuple(deal.amt, 38):lag{order_by = deal.id.key[1]}
out.c039 = tq.tuple(deal.amt, 39):lag{order_by = deal.id.key[1]}
out.c040 = tq.tuple(deal.amt, 40):lag{order_by = deal.id.key[1]}
out.c041 = tq.tuple(deal.amt, 41):lag{order_by = deal.id.key[1]}
out.c042 = tq.tuple(deal.amt, 42):lag{order_by = deal.id.key[1]}
out.c043 = tq.tuple(deal.amt, 43):lag{order_by = deal.id.key[1]}
out.c044 = tq.tuple(deal.amt, 44):lag{order_by = deal.id.key[1]}
out.c045 = tq.tuple(deal.amt, 45):lag{order_by = deal.id.key[1]}
out.c046 = tq.tuple(deal.amt, 46):lag{order_by = deal.id.key[1]}
out.c047 = tq.tuple(deal.amt, 47):lag{order_by = deal.id.key[1]}
out.c048 = tq.tuple(deal.amt, 48):lag{order_by = deal.id.key[1]}
out.c049 = tq.tuple(deal.amt, 49):lag{order_by = deal.id.key[1]}
out.c050 = tq.tuple(deal.amt, 50):lag{order_by = deal.id.key[1]}
return out
