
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
out.c01 = Deal:case{{deal.isu, tq.tuple(deal.amt / 1, 1)}}
out.c02 = Deal:case{{deal.isu, tq.tuple(deal.amt / 2, 2)}}
out.c03 = Deal:case{{deal.isu, tq.tuple(deal.amt / 3, 3)}}
out.c04 = Deal:case{{deal.isu, tq.tuple(deal.amt / 4, 4)}}
out.c05 = Deal:case{{deal.isu, tq.tuple(deal.amt / 5, 5)}}
out.c06 = Deal:case{{deal.isu, tq.tuple(deal.amt / 6, 6)}}
out.c07 = Deal:case{{deal.isu, tq.tuple(deal.amt / 7, 7)}}
out.c08 = Deal:case{{deal.isu, tq.tuple(deal.amt / 8, 8)}}
out.c09 = Deal:case{{deal.isu, tq.tuple(deal.amt / 9, 9)}}
out.c10 = Deal:case{{deal.isu, tq.tuple(deal.amt / 10, 10)}}
out.c11 = Deal:case{{deal.isu, tq.tuple(deal.amt / 11, 11)}}
out.c12 = Deal:case{{deal.isu, tq.tuple(deal.amt / 12, 12)}}
out.c13 = Deal:case{{deal.isu, tq.tuple(deal.amt / 13, 13)}}
out.c14 = Deal:case{{deal.isu, tq.tuple(deal.amt / 14, 14)}}
out.c15 = Deal:case{{deal.isu, tq.tuple(deal.amt / 15, 15)}}
out.c16 = Deal:case{{deal.isu, tq.tuple(deal.amt / 16, 16)}}
out.c17 = Deal:case{{deal.isu, tq.tuple(deal.amt / 17, 17)}}
out.c18 = Deal:case{{deal.isu, tq.tuple(deal.amt / 18, 18)}}
out.c19 = Deal:case{{deal.isu, tq.tuple(deal.amt / 19, 19)}}
out.c20 = Deal:case{{deal.isu, tq.tuple(deal.amt / 20, 20)}}
return out
