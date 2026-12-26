local report = tq.namespace("probe_x03")
local m = tq.namespace("m3")
m.Ghost = tq.dimension{key = tq.Integer}
local g = m.Ghost:with_namespace(m)

local s = tq.namespace("s")
local v = s.Deal:with_namespace(report)
v.identifier = s.Deal:with_namespace(s).id.key[1]
v.g = g.id.key[1]:inverse(s.Deal:with_namespace(s).aid)
return v
