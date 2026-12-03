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

local k1 = tq.tuple{tag = deal.tag, u = tq.unit}
local k2 = tq.tuple{tag = tq.unit, u = tq.unit}
local cube = tq.one_of{k1:image(), k2:image()}
local out = cube:with_namespace(O)
out.j = cube
return out
