local s = tq.namespace("rf")
local dwh = tq.namespace("rfdwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local A, a = base("A", tq.Integer, {name = tq.String}, {{ID = 1, NAME = "a1"}, {ID = 2, NAME = "a2"}})
local B, b = base("B", tq.Integer, {name = tq.String}, {{ID = 1, NAME = "b1"}, {ID = 3, NAME = "b3"}})
local C, c = base("C", tq.Integer, {name = tq.String}, {{ID = 1, NAME = "c1"}})
local Sale, d = base("Sale", tq.Integer, {k = tq.Integer | nil, t = tq.Integer | nil, u = tq.Integer | nil, amt = tq.Integer}, {
  {ID = 1, K = 1, T = 1, U = 1, AMT = 10},
  {ID = 2, K = 1, T = 1, U = 3, AMT = 20},
  {ID = 3, K = 2, T = 1, U = 1, AMT = 30},
  {ID = 4, K = 2, T = 3, AMT = 40},
  {ID = 5, K = 3, T = 1, U = 2, AMT = 50},
  {ID = 6, K = 1, T = 2, U = 1, AMT = 60},
  {ID = 7, K = 2, T = 9, U = 9, AMT = 70},
  {ID = 8, AMT = 80}})
local party = Sale:case{{d.k:eq(1), a.id:inverse(d.t)}, {d.k:eq(2), b.id:inverse(d.t)}, {d.k:eq(3), c.id:inverse(d.t)}}
local o = Sale:with_namespace(O)
o.id = d.id
local p2 = a.id:inverse(d.u):coalesce(b.id:inverse(d.t))
o.p = p2
o.pa = a.id:inverse(d.u)
o.pb = b.id:inverse(d.t)
return o
