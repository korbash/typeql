
local m = tq.namespace("m")
local s = tq.namespace("s")
m.Ghost = tq.dimension{key = tq.Integer}
local g = m.Ghost:with_namespace(m)

g:declare("label", tq.String)
--STORAGE--
local deal = s.Deal:with_namespace(m)
deal.ghost = g.id.key[1]:inverse(s.Deal:with_namespace(s).aid)
