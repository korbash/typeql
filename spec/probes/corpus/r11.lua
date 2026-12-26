
local s = tq.namespace("schema_only")
s.Thing = tq.dimension{key = tq.Integer}
local t = s.Thing:with_namespace(s)

t:declare("label", tq.String)
return s.Thing
