local tq = require("typeql")
local f = require("inverse_shapes")()
local t = f.target
local out = tq.namespace("inverse_shapes").Target:with_namespace(tq.file_namespace("o"))
out.v = t.id:inverse(t.id):with_namespace(tq.namespace("inverse_shapes")).value
return out
