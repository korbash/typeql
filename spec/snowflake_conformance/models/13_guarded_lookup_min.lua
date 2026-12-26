
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local Dt, dt = base("Dt", tq.Integer, {label = tq.String}, {
  {ID = 7, LABEL = "seven"},
  {ID = 3, LABEL = "three"},
})
local A, a = base("A", tq.Integer, {ok = tq.Bool, r = tq.Integer}, {
  {ID = 1, OK = true, R = 7},
  {ID = 2, OK = false, R = 3},
  {ID = 3, OK = true, R = 5},
})
local ref = A:case{{a.ok, dt.id.key[1]:inverse(a.r)}}
local out = A:with_namespace(O)
out.identifier = a.id.key[1]
out.label = ref.label
return out
