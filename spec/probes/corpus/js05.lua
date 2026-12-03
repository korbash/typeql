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

local base = require("support")(s, dwh)
local P, p = base("P", tq.Integer, {name = tq.String}, {{ID = 1, NAME = "p\"one"}, {ID = 2, NAME = "two"}})
P._value = p.name
local Z, z = base("Z", tq.Integer, {num = tq.Number | nil}, {{ID = 1, NUM = 1.5}, {ID = 2}})
Z._value = z.num
local out = Deal:with_namespace(O)
out.id = deal.id
local pr = p.id:inverse(deal.day)
local zr = z.id:inverse(deal.day)
out.j = tq.tuple(pr, zr)
out.o = tq.tuple{p = pr, z = zr, n = tq.tuple(zr, pr)}
out.pz = deal:case{{deal.isu, pr}, default = zr}
out.tz = tq.tuple(deal:case{{deal.isu, pr}, default = zr}, 0)
return out
