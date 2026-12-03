local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
-- Integer 42 vs String "42" in tuple key
local k1 = Deal:case{{deal.isu:is(true), deal.aid}, default = deal:case{{deal.aid:eq(42), "42"}, default = "x"}}
local key = tq.tuple(k1, 1)
local I = key:image{"k", "one"}
I.n = Deal:count{by = key}
return I
