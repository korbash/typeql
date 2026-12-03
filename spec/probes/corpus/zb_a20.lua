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
return out
