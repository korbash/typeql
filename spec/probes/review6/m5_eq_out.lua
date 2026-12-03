local tq = require("typeql")
local s = tq.namespace("clock")
tq.use(s)
tq.set_default_namespace(s)
s.Events = tq.dimension()
local Events = s.Events
Events:declare("id", tq.Integer, {inverse = true})
Events:declare("moment", tq.Time)
Events:declare("status", tq.String)
Events:declare("text", tq.String)
local events = Events:materialized_as{database = "fixture", table = "ev"}
events.ID = events.id
events.MOMENT = events.moment
events.STATUS = events.status
events.TEXT = events.text
s.Ev = events
Events:from{s.Ev}
local start = tq.value(tq.Time, "2024-03-31T23:00:00+00:00")
local cutoff = tq.value(tq.Time, "2024-04-01T02:00:00+02:00")
local output = tq.file_namespace("output")
s.Win = Events:filter(Events.moment:gte(start):and_(Events.moment:lt(cutoff)))
s.Paid = Events:filter(Events.status:eq("paid"))
local out = s.Paid:with_namespace(output)
out.id = Events.id
out.d = Events.text:to_date()
return out
