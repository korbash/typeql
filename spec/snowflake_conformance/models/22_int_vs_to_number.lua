local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local A, a = base("A", tq.Integer, {k = tq.Integer, p = tq.String}, {
  {ID = 1, K = 9007199254740993, P = "9007199254740992"},
  {ID = 2, K = 9007199254740993, P = "9007199254740993"},
  {ID = 3, K = 1, P = "0.1"},
})
local out = A:with_namespace(O)
out.id = a.id
out.eq = a.k:eq(a.p:to_number())
out.diff = a.k - a.p:to_number()
out.pt = a.p:to_number() * 3
out.ptxt = a.p:to_number():to_string()
return out
