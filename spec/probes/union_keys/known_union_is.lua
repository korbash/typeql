local s = tq.use("union_known")
local E = s.Event
-- Which family the host belongs to.
local out = E:with_namespace(tq.file_namespace("output"))
out.n = E.id.key[1]
out.side = E.host:is(s.Side)
out.user = E.host:is(s.User)
return out
