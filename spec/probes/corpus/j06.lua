local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local D, d = base("D", tq.Integer, {a = tq.Integer | nil, b = tq.String | nil}, {{ID = 1, A = 1, B = "x"}, {ID = 2}, {ID = 3, A = 3}})
local out = D:with_namespace(O)
out.id = d.id
out.allnull = tq.tuple(d.a, d.b)
out.absent = d:case{{d.id:eq(1), tq.tuple(d.a, d.b)}}
out.nest = tq.tuple{inner = tq.tuple(d.a, tq.tuple{z = d.b, w = d.a}), u = tq.unit}
out.isdef = tq.tuple(d.a, d.b):is_not()
return out
