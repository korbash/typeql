tq.namespace("local_ph14").other = function()
local s = tq.namespace("s")
local m = tq.namespace("mo")
m.Ghost = tq.dimension{key = tq.Integer}
local g = m.Ghost:with_namespace(m)

local v = s.Deal:with_namespace(tq.file_namespace("oo"))
v.g = g.id.key[1]:inverse(s.Deal:with_namespace(s).aid)
return v
end
