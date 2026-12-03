local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
local nn = deal.isu:choose(nil, nil)
local key = tq.tuple{a = nn, t = deal.tag}
local I = key:image()
I.n = Deal:count{by = key}
local out = Deal:with_namespace(O)
return I
