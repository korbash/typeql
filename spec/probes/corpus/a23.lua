
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

s.UD = tq.dimension()
local ud = s.UD:with_namespace(s)
ud:declare("id", tq.product{u = User, d = tq.Integer}, {inverse = true})
ud:declare("w", tq.String)
local tt = tq.catalog{schema = s.UD, rows = {{U = 42, D = 1, W = "p"}, {U = 42, D = 2, W = "q"}, {U = 7, D = 2, W = "r"}, {U = 1, D = 9, W = "s"}}}
tt.U = ud.id.u.id; tt.D = ud.id.d; tt.W = ud.w
dwh.UD = tt; ud:require_storage{from = {dwh.UD}}
local f = ud.id:inverse(tq.tuple{u = user.id:inverse(deal.aid), d = deal.day})
local out = Deal:with_namespace(O)
out.id = deal.id
out.w = f:with_namespace(s).w
return out
