local tq = require("typeql")
local m = tq.namespace("m3")
m.Ghost = tq.dimension()
local g = m.Ghost:with_namespace(m)
g:declare("id", tq.Integer, {inverse = true})
local s = tq.namespace("s")
local v = s.Deal:with_namespace(tq.file_namespace("o3"))
v.id = s.Deal:with_namespace(s).id
v.g = g.id:inverse(s.Deal:with_namespace(s).aid)
return v
