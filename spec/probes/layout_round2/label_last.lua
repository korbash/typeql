local s = tq.namespace("rg")
local s2 = tq.namespace("rg2")
local dwh = tq.namespace("rgdwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local base2 = tq.use("probe_support").build(s2, tq.namespace("rgdwh2"))
local O = tq.file_namespace("output")
local A, a = base("A", tq.Integer, {name = tq.String}, {{ID = 1, NAME = "a1"}, {ID = 2, NAME = "a2"}})
local B, b = base("B", tq.Integer, {name = tq.String}, {{ID = 1, NAME = "b1"}, {ID = 2, NAME = "b2"}})
local Txt, t = base("Txt", tq.String, {name = tq.String}, {{ID = "1", NAME = "t1"}, {ID = "A", NAME = "tA"}})
local Num, nm = base("Num", tq.Number, {name = tq.String}, {{ID = 1, NAME = "n1"}, {ID = 1.5, NAME = "n15"}})
local A2, a2 = base2("A", tq.Integer, {name = tq.String}, {{ID = 1, NAME = "xa1"}, {ID = 2, NAME = "xa2"}})
local Sale, d = base("Sale", tq.Integer, {k = tq.Integer | nil, t = tq.Integer | nil, ts = tq.String | nil, tn = tq.Number | nil, amt = tq.Integer}, {
  {ID = 1, K = 1, T = 1, TS = "1", TN = 1, AMT = 10},
  {ID = 2, K = 2, T = 1, TS = "1", TN = 1, AMT = 20},
  {ID = 3, K = 3, T = 1, TS = "1", TN = 1, AMT = 30},
  {ID = 4, K = 4, T = 1, TS = "1", TN = 1, AMT = 40},
  {ID = 5, K = 5, T = 1, TS = "A", TN = 1.5, AMT = 50},
  {ID = 6, K = 1, T = 2, TS = "A", TN = 1.5, AMT = 60},
  {ID = 7, K = 2, T = 2, TS = "zz", TN = 2, AMT = 70},
  {ID = 8, K = 6, T = 1, AMT = 80},
  {ID = 9, K = 1, T = 1, AMT = 90}})
local o = Sale:with_namespace(O)
o.identifier = d.id.key[1]
local p = Sale:case{{d.k:eq(1), a.id.key[1]:inverse(d.t)}, {d.k:eq(2), b.id.key[1]:inverse(d.t)}, default = d.id.key[1]:literal("A", tq.String)}
o.n = Sale:count{by = p}:at(p)
return o
