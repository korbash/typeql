local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
-- image of 3-tuple vs nested pair: must be distinct structures
local a = tq.tuple(deal.tag, deal.isu, 1)
local b = tq.tuple(tq.tuple(deal.tag, deal.isu), 1)
local out = Deal:with_namespace(O)
out.id = deal.id
out.eq = a:eq(b)
return out
