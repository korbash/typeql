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

local v = t:case{{t.x:gt(0), t.x / t.x}, {t.x:lt(0), 0 - t.x}}
local out = T:with_namespace(O)
out.id = t.id
for i = 1, 12 do out["c" .. i] = tq.tuple(v, i) end
return out
