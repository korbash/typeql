local s = tq.use("union_known")
local E = s.Event
-- A profile or a side found by the code: only registered users are found.
local out = E:with_namespace(tq.file_namespace("output"))
out.n = E.id.key[1]
out.actor = E.actor.id.key[1]
return out
