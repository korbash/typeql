local tq = require("typeql")
local s = tq.namespace("schema_only")
s.Thing = tq.dimension()
local t = s.Thing:with_namespace(s)
t:declare("id", tq.Integer, {inverse = true})
t:declare("label", tq.String)
local c = tq.catalog{schema = s.Thing, rows = {{ID = 1, LABEL = "a"}}}
c.ID = t.id; c.LABEL = t.label
s.THING = c
t:from{s.THING}
return s.Thing
