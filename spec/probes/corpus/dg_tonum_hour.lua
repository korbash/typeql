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

local W3 = require("w3")(s, dwh)
local out = W3.G:with_namespace(O)
out.id = W3.g.id
out.n = W3.g.at:to_hour():to_number()
out.y = W3.g.at:to_year():to_number()
return out
