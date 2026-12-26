
local s = tq.namespace("s")
local m = tq.namespace("mc")
m.Ghost = tq.dimension{key = tq.Integer}
local g = m.Ghost:with_namespace(m)

local v = s.Deal:with_namespace(tq.file_namespace("oc"))
v.identifier = s.Deal:with_namespace(s).id.key[1]
v.g = g.id.key[1]:inverse(s.Deal:with_namespace(s).aid)
return v
