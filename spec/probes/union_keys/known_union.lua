local s = tq.use("union_known")
local E = s.Event
-- The host is a profile or a side, and both have one text in their key.
local out = E:with_namespace(tq.file_namespace("output"))
out.n = E.id.key[1]
out.host = E.host.id.key[1]
return out
