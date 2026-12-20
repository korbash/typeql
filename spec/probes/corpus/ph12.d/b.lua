tq.namespace("local_ph12").b = function()
local s = tq.namespace("s")
local m = tq.namespace("mb")
m.Ghost = tq.dimension{key = tq.Integer}
local g = m.Ghost:with_namespace(m)

local v = s.Deal:with_namespace(tq.file_namespace("ob"))
v.identifier = s.Deal:with_namespace(s).id.key[1]
v.g = g.id.key[1]:inverse(s.Deal:with_namespace(s).aid)
return v
end
