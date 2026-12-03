local tq = require("typeql")
local s = tq.namespace("s")
local m = tq.namespace("mg")
m.Ghost = tq.dimension()
local g = m.Ghost:with_namespace(m)
g:declare("id", tq.Integer, {inverse = true})
g:declare("label", tq.String)
return m
