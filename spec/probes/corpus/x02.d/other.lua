
local m = tq.namespace("m2")
m.Ghost = tq.dimension{key = tq.Integer}
local g = m.Ghost:with_namespace(m)

return m.Ghost
