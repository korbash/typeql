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
s.F0 = D
s.F1 = s.F0:filter(s.F0:with_namespace(s).amt:gt(-11))
s.F2 = s.F1:filter(s.F1:with_namespace(s).amt:gt(-12))
s.F3 = s.F2:filter(s.F2:with_namespace(s).amt:gt(-13))
s.F4 = s.F3:filter(s.F3:with_namespace(s).amt:gt(-14))
s.F5 = s.F4:filter(s.F4:with_namespace(s).amt:gt(-15))
s.F6 = s.F5:filter(s.F5:with_namespace(s).amt:gt(-16))
s.F7 = s.F6:filter(s.F6:with_namespace(s).amt:gt(-17))
s.F8 = s.F7:filter(s.F7:with_namespace(s).amt:gt(-18))
s.F9 = s.F8:filter(s.F8:with_namespace(s).amt:gt(-19))
s.F10 = s.F9:filter(s.F9:with_namespace(s).amt:gt(-20))
s.F11 = s.F10:filter(s.F10:with_namespace(s).amt:gt(-21))
s.F12 = s.F11:filter(s.F11:with_namespace(s).amt:gt(-22))
s.F13 = s.F12:filter(s.F12:with_namespace(s).amt:gt(-23))
s.F14 = s.F13:filter(s.F13:with_namespace(s).amt:gt(-24))
s.F15 = s.F14:filter(s.F14:with_namespace(s).amt:gt(-25))
s.F16 = s.F15:filter(s.F15:with_namespace(s).amt:gt(-26))
s.F17 = s.F16:filter(s.F16:with_namespace(s).amt:gt(-27))
s.F18 = s.F17:filter(s.F17:with_namespace(s).amt:gt(-28))
s.F19 = s.F18:filter(s.F18:with_namespace(s).amt:gt(-29))
s.F20 = s.F19:filter(s.F19:with_namespace(s).amt:gt(-30))
s.F21 = s.F20:filter(s.F20:with_namespace(s).amt:gt(-31))
s.F22 = s.F21:filter(s.F21:with_namespace(s).amt:gt(-32))
s.F23 = s.F22:filter(s.F22:with_namespace(s).amt:gt(-33))
s.F24 = s.F23:filter(s.F23:with_namespace(s).amt:gt(-34))
s.F25 = s.F24:filter(s.F24:with_namespace(s).amt:gt(-35))
s.F26 = s.F25:filter(s.F25:with_namespace(s).amt:gt(-36))
s.F27 = s.F26:filter(s.F26:with_namespace(s).amt:gt(-37))
s.F28 = s.F27:filter(s.F27:with_namespace(s).amt:gt(-38))
s.F29 = s.F28:filter(s.F28:with_namespace(s).amt:gt(-39))
s.F30 = s.F29:filter(s.F29:with_namespace(s).amt:gt(-40))
s.F31 = s.F30:filter(s.F30:with_namespace(s).amt:gt(-41))
s.F32 = s.F31:filter(s.F31:with_namespace(s).amt:gt(-42))
local fl = s.F32:with_namespace(s)
local o = s.F32:with_namespace(O)
o.identifier = fl.id.key[1]
o.bn = person(fl.bk).name
o.s = fl.amt:sum{by = fl.g}:at(fl.g)
return o
