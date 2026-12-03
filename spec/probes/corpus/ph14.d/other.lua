local tq = require("typeql")
local s = tq.namespace("s")
local m = tq.namespace("mo")
m.Ghost = tq.dimension()
local g = m.Ghost:with_namespace(m)
g:declare("id", tq.Integer, {inverse = true})
local v = s.Deal:with_namespace(tq.file_namespace("oo"))
v.g = g.id:inverse(s.Deal:with_namespace(s).aid)
return v
