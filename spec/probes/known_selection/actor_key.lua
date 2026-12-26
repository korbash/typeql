local s = tq.use("known_selection")
local E = s.Event
-- The published key of the actor, and the events of each actor.
local out = E:with_namespace(tq.file_namespace("output"))
out.n = E.id.key[1]
out.key = E.actor_key
out.side = E.actor:is(s.Side)
out.events = E:count{by = E.actor}:at(E.actor)
return out
