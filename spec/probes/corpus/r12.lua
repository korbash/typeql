
local s = tq.namespace("schema_only")
s.Thing = tq.dimension{key = tq.Integer}
local t = s.Thing:with_namespace(s)

t:declare("label", tq.String)
local c = tq.catalog{schema = s.Thing, rows = {{ID = 1, LABEL = "a"}}}
c.ID = t.id.key[1]; c.LABEL = t.label
s.THING = c
t:require_storage{from = {s.THING}}
return s.Thing
