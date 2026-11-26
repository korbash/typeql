local tq = require("typeql")
local s = tq.namespace("clock")
tq.use(s)
tq.set_default_namespace(s)
s.Events = tq.dimension()
local Events = s.Events
Events:declare("id", tq.Integer, {inverse = true})
Events:declare("moment", tq.Time)
Events:declare("ltz", tq.Time)
Events:declare("tz", tq.Time)
Events:declare("date", tq.Day)
Events:declare("text", tq.String)
local events = Events:materialized_as{database = "fixture", table = "native_clock"}
events.ID = events.id
events.MOMENT = events.moment
events.LTZ = events.ltz
events.TZ = events.tz
events.DAY = events.date
events.TEXT = events.text
s.NativeClock = events
Events:from{s.NativeClock}
local start = tq.value(tq.Time, "2024-03-31T23:00:00+00:00")
local cutoff = tq.value(tq.Time, "2024-04-01T02:00:00+02:00")
local output = tq.file_namespace("output")
output.Window = Events:filter(Events.moment:gte(start):and_(Events.moment:lt(cutoff)))
local out = output.Window:with_namespace(output)
out.before_cutoff = Events.moment:lt(tq.value(tq.Time, "2024-04-01T00:00:00Z"))
out.day = Events.moment:to_day()
out.moment = Events.moment
out.date = Events.date
out.ltz = Events.ltz
out.tz = Events.tz
out.text = Events.text:to_datetime()
return out
