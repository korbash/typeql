local s = tq.use("union_known")
local E = s.Event
-- An ordinary table names a profile, a selection of the known users.
local out = E:with_namespace(tq.file_namespace("output"))
out.n = E.id.key[1]
out.member = E.member.id.key[1]
out.name = E.member.latest.name
return out
