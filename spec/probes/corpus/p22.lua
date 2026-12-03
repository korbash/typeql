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
local k1 = deal.tag
local I1 = k1:image{"t"}
I1.n = Deal:count{by = k1}
local k2 = ns.v
local I2 = k2:image{"t"}
I2.n = s.NoStore:count{by = k2}
local U = tq.one_of{I1, I2}
return U
