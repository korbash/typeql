
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
local s42 = Deal:case{{deal.tag:is("a"), "42"}, default = "x"}
local v = Deal:case{{deal.isu:is(true), deal.aid}, {deal.isu:is(false), s42}}
local w = Deal:case{{deal.isu:is(true), deal.id.key[1]:literal("42", tq.String)}, {deal.isu:is(false), deal.aid}}
local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
out.eq = v:eq(w)
out.ne = v:ne(w)
out.self = v:eq(v)
return out
