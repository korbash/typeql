local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local U, u = base("U", tq.Integer, {n = tq.Integer}, {
  {ID = 9007199254740993, N = 9007199254740993},
  {ID = 9007199254740992, N = 9007199254740992},
  {ID = 1, N = 9223372036854775807},
})
local out = U:with_namespace(O)
out.id = u.id
out.plus1 = u.n + 1
out.is_larger_id = u.n:eq(9007199254740993)
out.txt = u.id:to_string()
return out
