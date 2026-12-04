local report = tq.namespace("probe_x03")
local m = tq.namespace("m3")
m.Ghost = tq.dimension()
local g = m.Ghost:with_namespace(m)
g:declare("id", tq.Integer, {inverse = true})
local s = tq.namespace("s")
local v = s.Deal:with_namespace(report)
v.id = s.Deal:with_namespace(s).id
v.g = g.id:inverse(s.Deal:with_namespace(s).aid)
return v
