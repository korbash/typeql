
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
s.X = tq.one_of{User, Svc}
local X = s.X
X.k = X:case{{X:is(User), user.id.key[1]}, {X:is(Svc), svc.id.key[1]}}
local out = X:with_namespace(O)
out.k = X.k
out.e = X.k:eq(42)
out.f = X.k:eq("42")
out.rn = X.k:row_number{partition_by = X.k, order_by = X:case{{X:is(User), user.id.key[1]}, default = 0}}
return out
