local tq = require("typeql")
local s = tq.namespace("clock")
tq.use(s)
tq.set_default_namespace(s)
s.Events = tq.dimension()
local Events = s.Events
Events:declare("id", tq.Integer, {inverse = true})
Events:declare("a", tq.Number)
Events:declare("text", tq.String)
local events = Events:materialized_as{database = "fixture", table = "ev"}
events.ID = events.id
events.A = events.a
events.TEXT = events.text
s.Ev = events
Events:from{s.Ev}
local v = Events.a
local b = Events.a:gt(0)
for i = 1, 16 do b = b:and_(b:or_(Events.id:gt(i))) end
s.W1 = Events:filter(b)
s.W2 = s.W1:filter(Events.text:to_date():gt(tq.value(tq.Day, "2000-01-01")))
local output = tq.file_namespace("output")
local out = s.W2:with_namespace(output)
out.id = Events.id
return out
