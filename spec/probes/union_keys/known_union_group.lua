local s = tq.use("union_known")
local E = s.Event
-- Events by host: the user "swap" and the side "swap" stay apart.
local A = E.host:image()
A.code = A.id.key[1]
A.events = E:count{by = E.host}
return A
