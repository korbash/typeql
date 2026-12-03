local tq = require("typeql")
local m = tq.namespace("m2")
m.Ghost = tq.dimension()
local g = m.Ghost:with_namespace(m)
g:declare("id", tq.Integer, {inverse = true})
return m.Ghost
