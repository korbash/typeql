
local m = tq.namespace("m")
local s = tq.namespace("s")
m.Ghost = tq.dimension()
local g = m.Ghost:with_namespace(m)
g:declare("id", tq.Integer, {inverse = true})
g:declare("label", tq.String)
--STORAGE--
local deal = s.Deal:with_namespace(m)
deal.ghost = g.id:inverse(s.Deal:with_namespace(s).aid)
