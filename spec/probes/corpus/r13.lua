
local s = tq.namespace("schema_only")
s.Thing = tq.dimension{key = tq.Integer}
local t = s.Thing:with_namespace(s)

