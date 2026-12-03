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

local v = t:case{{t.big:lt(1000), t.big * 1000000000000}}
local out = T:with_namespace(O)
out.id = t.id
out.a = v
out.b = v + 1
out.c = tq.tuple(v, t.id)
out.d = v:to_string()
return out
