local tq = require("typeql")
local s = tq.namespace("schema_only")
s.Thing = tq.dimension()
local t = s.Thing:with_namespace(s)
t:declare("id", tq.Integer, {inverse = true})
t:declare("label", tq.String)
return s.Thing
