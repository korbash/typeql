
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

s.K = tq.dimension{key = tq.product{a = tq.Integer, b = tq.String}}
local k = s.K:with_namespace(s)

k:declare("v", tq.Integer)
local kt = tq.catalog{schema = s.K, rows = {{A = 1, B = "x", V = 10}, {A = 2, B = "y", V = 20}, {A = 3, B = "x", V = 30}}}
kt.A = k.id.key.a; kt.B = k.id.key.b; kt.V = k.v
dwh.K = kt; k:require_storage{from = {dwh.K}}
local base = tq.use("probe_support").build(s, dwh)
local D, d = base("D", tq.Integer, {r = tq.Integer | nil, kb = tq.String | nil}, {{ID = 1, R = 1, KB = "x"}, {ID = 2, R = 2, KB = "y"}, {ID = 3, R = 3, KB = "x"}, {ID = 4, R = 3, KB = "y"}, {ID = 5, KB = "x"}, {ID = 6, R = 2}, {ID = 7}})
s.KB = s.K:filter(k.v:gt(15))
local kb = s.KB:with_namespace(s)

local f = kb.id.key:inverse(tq.tuple{a = d.r, b = d.kb})
local out = D:with_namespace(O)
out.identifier = d.id.key[1]
out.rn = d.id.key[1]:row_number{partition_by = f, order_by = d.id.key[1]}
out.s = d.r:sum{by = f}:at(f)
return out
