local s = tq.namespace("eq")
local s2 = tq.namespace("eq2")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, tq.namespace("eqdwh"))
local base2 = tq.use("probe_support").build(s2, tq.namespace("eqdwh2"))
local O = tq.file_namespace("output")
local A, a = base("A", tq.Integer, {nm = tq.String}, {{ID = 1, NM = "a1"}, {ID = 2, NM = "a2"}})
local B, b = base("B", tq.Integer, {nm = tq.String}, {{ID = 1, NM = "b1"}, {ID = 2, NM = "b2"}})
local C, c = base("C", tq.Integer, {nm = tq.String}, {{ID = 1, NM = "c1"}})
local Num, nu = base("Num", tq.Number, {}, {{ID = 1}, {ID = 1.5}})
local AX, ax = base2("A", tq.Integer, {}, {{ID = 1}, {ID = 2}})
local Sale, d = base("Sale", tq.Integer, {k = tq.Integer | nil, t = tq.Integer | nil, u = tq.Integer | nil, tn = tq.Number | nil, ts = tq.String | nil, amt = tq.Integer}, {
  {ID = 1, K = 1, T = 1, U = 1, TN = 1, TS = "x", AMT = 1},
  {ID = 2, K = 2, T = 1, U = 7, TN = 1, TS = "x", AMT = 2},
  {ID = 3, K = 3, T = 1, TN = 1.5, TS = "y", AMT = 4},
  {ID = 4, K = 4, T = 2, U = 2, TN = 1, AMT = 8},
  {ID = 5, K = 1, T = 2, TN = 1, TS = "x", AMT = 16},
  {ID = 6, K = 2, T = 2, U = 1, TS = "z", AMT = 32},
  {ID = 7, T = 1, U = 2, TS = "x", AMT = 64},
  {ID = 8, K = 5, T = 1, U = 1, AMT = 128}})
local o = Sale:with_namespace(O)
o.identifier = d.id.key[1]
local function ab(swap)
  if swap then return Sale:case{{d.k:eq(2), a.id.key[1]:inverse(d.t)}, {d.k:eq(1), b.id.key[1]:inverse(d.t)}, {d.k:eq(3), c.id.key[1]:inverse(d.t)}, {d.k:eq(5), ax.id.key[1]:inverse(d.t)}} end
  return Sale:case{{d.k:eq(1), a.id.key[1]:inverse(d.t)}, {d.k:eq(2), b.id.key[1]:inverse(d.t)}, {d.k:eq(3), c.id.key[1]:inverse(d.t)}, {d.k:eq(5), ax.id.key[1]:inverse(d.t)}}
end
local q = Sale:case{{d.k:eq(1), a.id.key[1]:inverse(d.t)}, {d.k:eq(2), b.id.key[1]:inverse(d.t)}}
local ma = d.amt:sum{by = tq.tuple{p = a.id.key[1]:inverse(d.t), z = d.id.key[1]:literal(0, tq.Integer)}}
o.ma_q = ma:at(tq.tuple{p = q, z = d.id.key[1]:literal(0, tq.Integer)})
return o
