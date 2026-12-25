local s = tq.use("union_known")
local E = s.Event
-- The type and the whole ID tell the two families of one text apart.
local out = E:with_namespace(tq.file_namespace("output"))
out.n = E.id.key[1]
out.host = E.host.id
out.kind = E.host.id.type
return out
