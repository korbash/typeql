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

local bo = t:case{{t.s:eq("true"):or_(t.s:eq("false")), t.s:to_boolean()}}
local out = T:with_namespace(O)
out.id = t.id
out.a = bo
out.b = tq.tuple(bo, t.id)
out.c = tq.tuple{x = bo, y = bo}
out.d = bo:to_string()
return out
