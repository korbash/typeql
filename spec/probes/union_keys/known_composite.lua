local s = tq.use("union_known")
local E = s.Event
-- Only a place has a second component and a named key.
local out = E:with_namespace(tq.file_namespace("output"))
out.n = E.id.key[1]
out.first = E.where.id.key[1]
out.second = E.where.id.key[2]
return out
