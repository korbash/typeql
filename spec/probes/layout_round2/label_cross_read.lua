local s = tq.namespace("rh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, tq.namespace("rhdwh"))
local O = tq.file_namespace("output")
local A, a = base("A", tq.Integer, {name = tq.String}, {{ID = 1, NAME = "x"}, {ID = 2, NAME = "y"}})
local B, b = base("B", tq.Integer, {name = tq.String}, {{ID = 1, NAME = "x"}, {ID = 2, NAME = "y"}})
local Txt, t = base("Txt", tq.String, {name = tq.String}, {{ID = "A", NAME = "tA"}, {ID = "B", NAME = "tB"}})
local Sale, d = base("Sale", tq.Integer, {k = tq.Integer | nil, t = tq.Integer | nil, ts = tq.String | nil, amt = tq.Integer}, {
  {ID = 1, K = 1, T = 1, TS = "A", AMT = 1},
  {ID = 2, K = 2, T = 1, TS = "A", AMT = 2},
  {ID = 3, K = 3, T = 1, TS = "A", AMT = 4},
  {ID = 4, K = 4, T = 2, TS = "B", AMT = 8},
  {ID = 5, K = 1, T = 2, TS = "B", AMT = 16},
  {ID = 6, K = 2, T = 2, TS = "zz", AMT = 32},
  {ID = 7, T = 1, TS = "A", AMT = 64}})
local o = Sale:with_namespace(O)
o.identifier = d.id.key[1]
local AB = Sale:case{{d.k:eq(1), a.id.key[1]:inverse(d.t)}, {d.k:eq(2), b.id.key[1]:inverse(d.t)}}
local V, v = base("Visit", tq.Integer, {k = tq.Integer, t = tq.Integer}, {{ID = 1, K = 1, T = 1}, {ID = 2, K = 9, T = 1}, {ID = 3, K = 2, T = 2}})
local p = Sale:case{{d.k:eq(1), a.id.key[1]:inverse(d.t)}, {d.k:eq(2), b.id.key[1]:inverse(d.t)}, default = d.id.key[1]:literal("A", tq.String)}
local vp = V:case{{v.k:eq(1), a.id.key[1]:inverse(v.t)}, {v.k:eq(2), b.id.key[1]:inverse(v.t)}, default = v.id.key[1]:literal("A", tq.String)}
local m = d.amt:sum{by = p}
local ov = V:with_namespace(O)
ov.identifier = v.id.key[1]
ov.s = m:at(vp)
return ov
