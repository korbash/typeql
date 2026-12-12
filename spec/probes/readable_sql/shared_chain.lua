-- Values that read each other: each level reads the previous one twice.
local ns = tq.file_namespace("model")
ns.Point = tq.dimension()
local p = ns.Point:with_namespace(ns)
p:declare("id", tq.Integer, {inverse = true})
p:declare("x", tq.Integer | nil)
local t = tq.catalog{schema = ns.Point, rows = {{ID = 1, X = 1}, {ID = 2, X = -2}, {ID = 3}}}
t.ID = p.id
t.X = p.x
ns.POINTS = t
p:require_storage{from = {ns.POINTS}}
local a = p.x * 2 + 1
local b = a * a + a
local output = tq.file_namespace("output")
output.Rows = ns.Point:filter(b:gt(0))
local out = output.Rows:with_namespace(output)
out.id = p.id
out.a = a
out.b = b
out.c = b * 3 - a
return out
