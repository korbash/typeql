
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
s.X = tq.one_of{User, Bot}
local X = s.X
X.k = X:case{{X:is(User), user.id.key[1]}, {X:is(Bot), bot.id.key[1]}}
X.r = X:case{{X:is(User), user.id.key[1]:inverse(user.id.key[1])}, {X:is(Bot), bot.id.key[1]:inverse(bot.id.key[1])}}
local key = tq.tuple{k = X.k, b = X:is(Bot)}
local I = key:image()
I.n = X:count{by = key}
I.u = X.k:uniq{by = key}
return I
