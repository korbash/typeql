
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

local base = tq.use("probe_support").build(s, dwh)
local P, p = base("P", tq.Integer, {name = tq.String}, {{ID = 1, NAME = "p\"one"}, {ID = 2, NAME = "two"}})
local Z, z = base("Z", tq.Integer, {num = tq.Number | nil}, {{ID = 1, NUM = 1.5}, {ID = 2}})
local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
local pr = p.id.key[1]:inverse(deal.day):with_namespace(s).name
local zr = z.id.key[1]:inverse(deal.day):with_namespace(s).num
out.j = tq.tuple(pr, zr)
out.o = tq.tuple{p = pr, z = zr, n = tq.tuple(zr, pr)}
out.pz = deal:case{{deal.isu, pr}, default = zr}
out.tz = tq.tuple(deal:case{{deal.isu, pr}, default = zr}, 0)
return out
