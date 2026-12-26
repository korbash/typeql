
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
local Dt, dt = base("Dt", tq.Number, {label = tq.String}, {
  {ID = 7, LABEL = "seven"},
  {ID = 3, LABEL = "three"},
})
local ref = A:case{{kref.isnum, dt.id.key[1]:inverse(a.p:to_number())}}
local out = A:with_namespace(O)
out.identifier = a.id.key[1]
out.label = ref.label
dt.cnt = A:count{by = ref}
out.cnt = ref.cnt
return out
