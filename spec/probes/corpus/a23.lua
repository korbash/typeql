
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

s.UD = tq.dimension{key = tq.String}
local ud = s.UD:with_namespace(s)
ud:declare("identifier", tq.product{u = User, d = tq.Integer}, {inverse = true})
ud.w = ud.id.key[1]
local tt = tq.catalog{schema = s.UD, rows = {{U = 42, D = 1, W = "p"}, {U = 42, D = 2, W = "q"}, {U = 7, D = 2, W = "r"}, {U = 1, D = 9, W = "s"}}}
tt.U = ud.identifier.u.id.key[1]; tt.D = ud.identifier.d; tt.W = ud.id.key[1]
dwh.UD = tt; ud:require_storage{from = {dwh.UD}}
local f = ud.identifier:inverse(tq.tuple{u = user.id.key[1]:inverse(deal.aid), d = deal.day})
local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
out.w = f:with_namespace(s).w
return out
