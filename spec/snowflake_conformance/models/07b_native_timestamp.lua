local tq = require("typeql")
local s = tq.namespace("clock")
tq.use(s)
tq.set_default_namespace(s)
s.Events = tq.dimension()
local Events = s.Events
Events:declare("id", tq.Integer, {inverse = true})
Events:declare("moment", tq.Time)
local events = Events:materialized_as{database = "fixture", table = "native_clock"}
events.ID = events.id
events.MOMENT = events.moment
s.NativeClock = events
Events:from{s.NativeClock}
local out = Events:with_namespace(tq.file_namespace("output"))
out.before_cutoff = Events.moment:lt(tq.value(tq.Time, "2024-04-01T00:00:00Z"))
out.day = Events.moment:to_day()
out.moment = Events.moment
return out
