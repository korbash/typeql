local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local D, d = base("D", tq.Integer, {x = tq.Number}, {
  {ID = 1, X = 9007199254740993}, {ID = 2, X = 9007199254740992}, {ID = 3, X = 0.1}})
local img = d.x:image{"x"}
img.n = D:count{by = d.x}
img.delta = img.x - 9007199254740992
img.s = img.x:to_string()
return img
