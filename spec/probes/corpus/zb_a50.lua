local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = require("w2")(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

local out = Deal:with_namespace(O)
out.id = deal.id
out.c001 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 1):lag{order_by = deal.id}
out.c002 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 2):lag{order_by = deal.id}
out.c003 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 3):lag{order_by = deal.id}
out.c004 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 4):lag{order_by = deal.id}
out.c005 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 5):lag{order_by = deal.id}
out.c006 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 6):lag{order_by = deal.id}
out.c007 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 7):lag{order_by = deal.id}
out.c008 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 8):lag{order_by = deal.id}
out.c009 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 9):lag{order_by = deal.id}
out.c010 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 10):lag{order_by = deal.id}
out.c011 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 11):lag{order_by = deal.id}
out.c012 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 12):lag{order_by = deal.id}
out.c013 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 13):lag{order_by = deal.id}
out.c014 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 14):lag{order_by = deal.id}
out.c015 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 15):lag{order_by = deal.id}
out.c016 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 16):lag{order_by = deal.id}
out.c017 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 17):lag{order_by = deal.id}
out.c018 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 18):lag{order_by = deal.id}
out.c019 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 19):lag{order_by = deal.id}
out.c020 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 20):lag{order_by = deal.id}
out.c021 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 21):lag{order_by = deal.id}
out.c022 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 22):lag{order_by = deal.id}
out.c023 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 23):lag{order_by = deal.id}
out.c024 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 24):lag{order_by = deal.id}
out.c025 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 25):lag{order_by = deal.id}
out.c026 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 26):lag{order_by = deal.id}
out.c027 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 27):lag{order_by = deal.id}
out.c028 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 28):lag{order_by = deal.id}
out.c029 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 29):lag{order_by = deal.id}
out.c030 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 30):lag{order_by = deal.id}
out.c031 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 31):lag{order_by = deal.id}
out.c032 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 32):lag{order_by = deal.id}
out.c033 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 33):lag{order_by = deal.id}
out.c034 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 34):lag{order_by = deal.id}
out.c035 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 35):lag{order_by = deal.id}
out.c036 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 36):lag{order_by = deal.id}
out.c037 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 37):lag{order_by = deal.id}
out.c038 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 38):lag{order_by = deal.id}
out.c039 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 39):lag{order_by = deal.id}
out.c040 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 40):lag{order_by = deal.id}
out.c041 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 41):lag{order_by = deal.id}
out.c042 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 42):lag{order_by = deal.id}
out.c043 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 43):lag{order_by = deal.id}
out.c044 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 44):lag{order_by = deal.id}
out.c045 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 45):lag{order_by = deal.id}
out.c046 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 46):lag{order_by = deal.id}
out.c047 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 47):lag{order_by = deal.id}
out.c048 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 48):lag{order_by = deal.id}
out.c049 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 49):lag{order_by = deal.id}
out.c050 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 50):lag{order_by = deal.id}
return out
