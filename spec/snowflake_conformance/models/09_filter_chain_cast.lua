local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local A, a = base("A", tq.Integer, {kind = tq.String, p = tq.String}, {
  {ID = 1, KIND = "num", P = "7"},
  {ID = 2, KIND = "txt", P = "abc"},
  {ID = 3, KIND = "num", P = "3"},
  {ID = 4, KIND = "txt", P = "12x"},
})
local nums = A:filter(a.kind:eq("num"))
local big = nums:filter(nums:with_namespace(s).p:to_number():gt(5))
s.Big = big
local out = s.Big:with_namespace(O)
out.id = a.id
out.p = a.p
return out
