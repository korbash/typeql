
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

s.N = tq.dimension()
local n = s.N:with_namespace(s)
n:declare("id", tq.Integer, {inverse = true})
n:declare("pid", tq.Integer | nil)
n:declare("name", tq.String)
local nt = tq.catalog{schema = s.N, rows = {{ID = 1, NAME = "n1"}, {ID = 2, PID = 1, NAME = "n2"}, {ID = 3, PID = 2, NAME = "n3"}, {ID = 4, PID = 9, NAME = "n4"}, {ID = 5, PID = 4, NAME = "n5"}}}
nt.ID = n.id; nt.PID = n.pid; nt.NAME = n.name
dwh.N = nt; n:require_storage{from = {dwh.N}}
n.parent = n.id:inverse(n.pid)
local out = s.N:with_namespace(O)
out.id = n.id
out.p1 = n.parent.name
out.p2 = n.parent.parent.name
out.p3 = n.parent.parent.parent.name
local gp = n.parent.parent
out.c = s.N:count{by = gp}:at(gp)
return out
