
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
s.X = tq.one_of{User, Bot}
local X = s.X
X.d = X:case{{X:is(Bot), user.score}}
X.e = X:case{{X:is(User), user.id.key[1] * 0.5}, default = X.d}
local out = X:with_namespace(O)
out.e = X.e
out.k = X:case{{X:is(User), user.name}, default = X.d}
return out
