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
out.c001 = user.id:inverse(deal.aid + 1):with_namespace(s).name
out.c002 = user.id:inverse(deal.aid + 2):with_namespace(s).name
out.c003 = user.id:inverse(deal.aid + 3):with_namespace(s).name
out.c004 = user.id:inverse(deal.aid + 4):with_namespace(s).name
out.c005 = user.id:inverse(deal.aid + 5):with_namespace(s).name
out.c006 = user.id:inverse(deal.aid + 6):with_namespace(s).name
out.c007 = user.id:inverse(deal.aid + 7):with_namespace(s).name
out.c008 = user.id:inverse(deal.aid + 8):with_namespace(s).name
out.c009 = user.id:inverse(deal.aid + 9):with_namespace(s).name
out.c010 = user.id:inverse(deal.aid + 10):with_namespace(s).name
out.c011 = user.id:inverse(deal.aid + 11):with_namespace(s).name
out.c012 = user.id:inverse(deal.aid + 12):with_namespace(s).name
out.c013 = user.id:inverse(deal.aid + 13):with_namespace(s).name
out.c014 = user.id:inverse(deal.aid + 14):with_namespace(s).name
out.c015 = user.id:inverse(deal.aid + 15):with_namespace(s).name
out.c016 = user.id:inverse(deal.aid + 16):with_namespace(s).name
out.c017 = user.id:inverse(deal.aid + 17):with_namespace(s).name
out.c018 = user.id:inverse(deal.aid + 18):with_namespace(s).name
out.c019 = user.id:inverse(deal.aid + 19):with_namespace(s).name
out.c020 = user.id:inverse(deal.aid + 20):with_namespace(s).name
return out
