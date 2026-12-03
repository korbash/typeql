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

s.TF = T:filter(t.ok)
local v = s.TF:with_namespace(s)
local out = s.TF:with_namespace(O)
out.id = t.id
out.a = tq.tuple(t.s:to_boolean():to_string(), 1)
out.b = tq.tuple(t.s:to_boolean():to_string(), 2)
out.c = t.s:to_boolean():to_string()
return out
