local s = tq.use("union_known")
local E = s.Event
-- An ordinary table names a known user. Event 2 names one without a state.
local out = E:with_namespace(tq.file_namespace("output"))
out.n = E.id.key[1]
out.owner = E.owner.id.key[1]
out.name = E.owner.latest.name
return out
