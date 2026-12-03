local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
local k = Deal:case{{deal.isu:is(true), tq.tuple{a = deal.amt, b = deal.tag}}, default = deal.tag}
local out = Deal:with_namespace(O)
out.id = deal.id
out.istup = k:is(tq.product{a = tq.Integer | nil, b = tq.String | nil})
out.isstr = k:is(tq.String)
return out
