local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local P, p = base("Person", tq.Integer, {name = tq.String, credit = tq.Integer | nil, tier = tq.Integer}, {
  {ID = 1, NAME = "Ada", CREDIT = 20, TIER = 1},
  {ID = 2, NAME = "Ben", CREDIT = 50, TIER = 2},
  {ID = 3, NAME = "Cy", TIER = 1},
  {ID = 4, NAME = "Dee", CREDIT = 70, TIER = 2}})
local R, r = base("Ord", tq.Integer, {bk = tq.Integer | nil}, {
  {ID = 101, BK = 1},
  {ID = 102, BK = 2},
  {ID = 103},
  {ID = 104, BK = 9}})
local D, d = base("Deal", tq.Integer, {bk = tq.Integer | nil, sk = tq.Integer | nil, ok = tq.Integer | nil, amt = tq.Integer | nil, g = tq.Integer | nil, day = tq.String | nil, w = tq.Integer | nil}, {
  {ID = 1, BK = 1, SK = 2, OK = 101, AMT = 10, G = 1, DAY = "2026-01-01", W = 2},
  {ID = 2, BK = 2, SK = 1, OK = 102, AMT = 5, G = 1, DAY = "bad", W = 0},
  {ID = 3, SK = 1, OK = 103, AMT = 7, G = 2, DAY = "2026-01-02", W = 1},
  {ID = 4, BK = 3, SK = 3, OK = 104, G = 2},
  {ID = 5, BK = 9, OK = 101, AMT = 3, DAY = "2026-01-01", W = 3},
  {ID = 6, BK = 1, SK = 4, AMT = 8, G = 1, DAY = "2026-01-03", W = 4},
  {ID = 7, BK = 4, SK = 9, OK = 102, AMT = -2, G = 3, DAY = "bad", W = 2},
  {ID = 8, BK = 2, SK = 2, OK = 101, AMT = 1, G = 2, DAY = "2026-01-02", W = 1}})
local Cal, cal = base("Cal", tq.Day, {name = tq.String}, {
  {ID = tq.value(tq.Day, "2026-01-01"), NAME = "jan1"}, {ID = tq.value(tq.Day, "2026-01-02"), NAME = "jan2"}})
local bref = p.id.key[1]:inverse(d.bk)
local sref = p.id.key[1]:inverse(d.sk)
local buyer = bref:with_namespace(s)
local seller = sref:with_namespace(s)
local oref = r.id.key[1]:inverse(d.ok)
local ord = oref:with_namespace(s)
local obref = p.id.key[1]:inverse(ord.bk)
local obuyer = obref:with_namespace(s)
local function person(k) return p.id.key[1]:inverse(k):with_namespace(s) end
local function calf(k) return cal.id.key[1]:inverse(k):with_namespace(s) end
local G1 = d.amt:gt(5)
local G2 = d.id.key[1]:ne(2):and_(d.id.key[1]:ne(7))
local Q, q = base("Q", tq.Integer, {lbl = tq.String}, {
  {ID = 1, LBL = "q1"}, {ID = 2, LBL = "q2"}, {ID = 3, LBL = "q3"}, {ID = 4, LBL = "q4"}})
local function qref(k) return q.id.key[1]:inverse(k):with_namespace(s) end
s.Rich = P:filter(p.credit:gt(30))
local rich = s.Rich:with_namespace(s)
local function richref(k) return rich.id.key[1]:inverse(k):with_namespace(s) end
local o = D:with_namespace(O)
o.identifier = d.id.key[1]
local rq = D:case{{d.id.key[1]:lte(2), person(d.bk)}, default = qref(d.bk)}
local e = D:case{{rq:is(P), rq.name}, default = "q"}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(2), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(3), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(4), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(5), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(6), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(7), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(8), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(9), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(10), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(11), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(12), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(13), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(14), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(15), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(16), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(17), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(18), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(19), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(20), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(21), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(22), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(23), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(24), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(25), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(26), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(27), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(28), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(29), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(30), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(31), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(32), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(33), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(34), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(35), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(36), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(37), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(38), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(39), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(40), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(41), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(42), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(43), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(44), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(45), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(46), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(47), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(48), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(49), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(50), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(51), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(52), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(53), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(54), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(55), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(56), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(57), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(58), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(59), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(60), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(61), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(62), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(63), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(64), e:lower()}, default = e}
e = D:case{{rq:is(Q), e:upper()}, {d.amt:gt(65), e:lower()}, default = e}
o.x = e
return o
