local s = tq.use("union_known")
local E = s.Event
-- One text is the key of a user and of a side: it finds no single actor.
local found = s.Actor.id.key[1]:inverse(E.code)
local out = E:with_namespace(tq.file_namespace("output"))
out.n = E.id.key[1]
out.found = found.id
return out
