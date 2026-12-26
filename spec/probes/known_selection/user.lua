local s = tq.use("known_selection")
local E = s.Event
-- A profile found by the code: the inverse of the key looks in the selection
-- of the known keys, so a key that is not registered now is not found.
local out = E:with_namespace(tq.file_namespace("output"))
out.n = E.id.key[1]
out.found = E.user:is_not()
out.code = E.user.id.key[1]
out.registered = E.user.registered
return out
