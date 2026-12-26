local s = tq.use("known_selection")
local E = s.Event
-- The actors that events name, with the events of each.
local A = E.actor:image{"actor"}
A.code = A.actor.id.key[1]
A.kind = A.actor.id.type
A.events = E:count{by = E.actor}
return A
