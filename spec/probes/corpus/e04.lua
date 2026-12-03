local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
-- Integer 10 vs Number 10.0 ARE equal -> one group
local k1 = Deal:case{{deal.amt:eq(10), deal.amt}, {deal.amt:eq(20), deal.amt / 2}, default = deal.amt}
local key = tq.tuple(k1, "c")
local I = key:image{"k", "c"}
I.n = Deal:count{by = key}
return I
