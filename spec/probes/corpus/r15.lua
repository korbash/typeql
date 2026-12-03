local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
-- same, but returned view shows the published metric (visible via tq.use(s))
s.NoStore = tq.dimension()
local ns = s.NoStore:with_namespace(s)
ns:declare("id", tq.Integer, {inverse = true})
deal.ghost = ns.id:inverse(deal.aid)
return Deal
