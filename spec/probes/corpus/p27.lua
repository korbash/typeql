local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
s.NoStore = tq.dimension()
local ns = s.NoStore:with_namespace(s)
ns:declare("id", tq.Integer, {inverse = true})
ns:declare("v", tq.Integer)
User._value = ns.id:inverse(user.id):with_namespace(s).v
local out = Deal:with_namespace(O)
out.id = deal.id
out.u = tq.tuple(user.id:inverse(deal.aid), 0)
return out
