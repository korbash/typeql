local s = tq.use("union_known")
local E = s.Event
-- A known user or a side found by the code. User u2 never registered and
-- u3 is deleted: both are known. Nobody knows u9.
local out = E:with_namespace(tq.file_namespace("output"))
out.n = E.id.key[1]
out.code = E.party.id.key[1]
out.party = E.party.id
out.kind = E.party.id.type
return out
