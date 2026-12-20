
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local K, k = base("K", tq.String, {isnum = tq.Bool}, {
  {ID = "num", ISNUM = true},
  {ID = "txt", ISNUM = false},
})
local A, a = base("A", tq.Integer, {kind = tq.String, p = tq.String}, {
  {ID = 1, KIND = "num", P = "7"},
  {ID = 2, KIND = "txt", P = "abc"},
  {ID = 3, KIND = "num", P = "3"},
  {ID = 4, KIND = "txt", P = "12x"},
})
local kref = k.id.key[1]:inverse(a.kind)
local nums = A:filter(kref.isnum)
s.Big = nums:filter(nums:with_namespace(s).p:to_number():gt(5))
local out = s.Big:with_namespace(O)
out.identifier = a.id.key[1]
out.p = a.p
return out
