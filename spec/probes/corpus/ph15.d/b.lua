tq.namespace("local_ph15").b = function()
local s = tq.namespace("s")
local m = tq.namespace("mb")
m.Ghost = tq.dimension()
local g = m.Ghost:with_namespace(m)
g:declare("id", tq.Integer, {inverse = true})
local v = s.Deal:with_namespace(tq.file_namespace("ob"))
v.id = s.Deal:with_namespace(s).id
v.g = g.id:inverse(s.Deal:with_namespace(s).aid)
return v
end
