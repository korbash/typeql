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

local lr = ref:lag{partition_by = deal.isu, order_by = deal.id}
local out = Deal:with_namespace(O)
out.id = deal.id
out.isu = lr:is(User)
out.isb = lr:is(Bot)
out.n = lr:with_namespace(s).name
return out
