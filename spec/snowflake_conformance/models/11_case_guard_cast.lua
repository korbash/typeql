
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
local val = A:case{{kref.isnum, a.p:to_number() * 2}, default = -1}
local out = A:with_namespace(O)
out.identifier = a.id.key[1]
out.v = val
k.tot = A:case{{kref.isnum, a.p:to_number()}}:sum{by = kref}
out.tot = kref.tot
return out
