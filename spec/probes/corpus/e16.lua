local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
local k = Deal:case{{deal.id:lt(5), tq.tuple(deal.tag, deal.isu, 1)}, default = tq.tuple(tq.tuple(deal.tag, deal.isu), 1)}
local I = k:image()
I.n = Deal:count{by = k}
I.k = k
return I
