
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

s.NK = tq.dimension()
local nk = s.NK:with_namespace(s)
nk:declare("id", tq.product{a = tq.Integer, b = tq.String | nil}, {inverse = true})
nk:declare("v", tq.Integer)
local kt = tq.catalog{schema = s.NK, rows = {{A = 1, B = "x", V = 10}, {A = 2, V = 20}, {A = 3, B = "", V = 30}}}
kt.A = nk.id.a; kt.B = nk.id.b; kt.V = nk.v
dwh.NK = kt; nk:require_storage{from = {dwh.NK}}
local base = tq.use("probe_support").build(s, dwh)
local D, d = base("D", tq.Integer, {r = tq.Integer | nil, kb = tq.String | nil}, {{ID = 1, R = 1, KB = "x"}, {ID = 2, R = 2}, {ID = 3, R = 3, KB = ""}, {ID = 4, R = 3}, {ID = 5, R = 2, KB = "x"}, {ID = 6}})
s.NB = s.NK:filter(nk.v:gt(15))
local f = s.NB:with_namespace(s).id:inverse(tq.tuple{a = d.r, b = d.kb})
local out = tq.Unit:with_namespace(O)
out.c = f:count()
out.g = D:count{by = f}:count()
out.m = D:filter(f:is(nil)):count()
out.s = f:with_namespace(s).v:sum()
return out
