
local s = tq.namespace("s")
local m = tq.namespace("mg")
m.Ghost = tq.dimension{key = tq.Integer}
local g = m.Ghost:with_namespace(m)
g.identifier = g.id.key[1]
g:declare("label", tq.String)
return m
