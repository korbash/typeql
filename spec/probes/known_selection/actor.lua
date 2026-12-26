local s = tq.use("known_selection")
local E = s.Event
-- The side of the exchange or else a profile: the default branch of the
-- choice looks in the selection of the known keys.
local out = E:with_namespace(tq.file_namespace("output"))
out.n = E.id.key[1]
out.actor = E.actor.id.key[1]
out.kind = E.actor.id.type
return out
