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
local out = T:with_namespace(O)
out.id = t.id
local g = t:case{{t.ok, t.ds:to_date()}}
out.g1 = g
out.g2 = g
out.y = t:case{{t.ok, t.ds:to_date():to_year():to_number()}}
out.a = t:case{{t.ok, t.ds:to_date()}}
out.b = t:case{{t.ok, t.ds:to_date()}}
out.c = t:case{{t.ok, t.ds:to_date()}}
return out
