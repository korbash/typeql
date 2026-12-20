
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local Dt, dt = base("Dt", tq.Integer, {label = tq.String}, {
  {ID = 9007199254740993, LABEL = "higher"},
  {ID = 9007199254740992, LABEL = "lower"},
})
local A, a = base("A", tq.Integer, {p = tq.String}, {
  {ID = 1, P = "9007199254740992"},
  {ID = 2, P = "9007199254740993"},
})
local ref = dt.id.key[1]:inverse(a.p:to_number())
local out = A:with_namespace(O)
out.identifier = a.id.key[1]
out.label = ref.label
return out
