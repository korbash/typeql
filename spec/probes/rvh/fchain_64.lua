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
s.F33 = s.F32:filter(s.F32:with_namespace(s).amt:gt(-43))
s.F34 = s.F33:filter(s.F33:with_namespace(s).amt:gt(-44))
s.F35 = s.F34:filter(s.F34:with_namespace(s).amt:gt(-45))
s.F36 = s.F35:filter(s.F35:with_namespace(s).amt:gt(-46))
s.F37 = s.F36:filter(s.F36:with_namespace(s).amt:gt(-47))
s.F38 = s.F37:filter(s.F37:with_namespace(s).amt:gt(-48))
s.F39 = s.F38:filter(s.F38:with_namespace(s).amt:gt(-49))
s.F40 = s.F39:filter(s.F39:with_namespace(s).amt:gt(-50))
s.F41 = s.F40:filter(s.F40:with_namespace(s).amt:gt(-51))
s.F42 = s.F41:filter(s.F41:with_namespace(s).amt:gt(-52))
s.F43 = s.F42:filter(s.F42:with_namespace(s).amt:gt(-53))
s.F44 = s.F43:filter(s.F43:with_namespace(s).amt:gt(-54))
s.F45 = s.F44:filter(s.F44:with_namespace(s).amt:gt(-55))
s.F46 = s.F45:filter(s.F45:with_namespace(s).amt:gt(-56))
s.F47 = s.F46:filter(s.F46:with_namespace(s).amt:gt(-57))
s.F48 = s.F47:filter(s.F47:with_namespace(s).amt:gt(-58))
s.F49 = s.F48:filter(s.F48:with_namespace(s).amt:gt(-59))
s.F50 = s.F49:filter(s.F49:with_namespace(s).amt:gt(-60))
s.F51 = s.F50:filter(s.F50:with_namespace(s).amt:gt(-61))
s.F52 = s.F51:filter(s.F51:with_namespace(s).amt:gt(-62))
s.F53 = s.F52:filter(s.F52:with_namespace(s).amt:gt(-63))
s.F54 = s.F53:filter(s.F53:with_namespace(s).amt:gt(-64))
s.F55 = s.F54:filter(s.F54:with_namespace(s).amt:gt(-65))
s.F56 = s.F55:filter(s.F55:with_namespace(s).amt:gt(-66))
s.F57 = s.F56:filter(s.F56:with_namespace(s).amt:gt(-67))
s.F58 = s.F57:filter(s.F57:with_namespace(s).amt:gt(-68))
s.F59 = s.F58:filter(s.F58:with_namespace(s).amt:gt(-69))
s.F60 = s.F59:filter(s.F59:with_namespace(s).amt:gt(-70))
s.F61 = s.F60:filter(s.F60:with_namespace(s).amt:gt(-71))
s.F62 = s.F61:filter(s.F61:with_namespace(s).amt:gt(-72))
s.F63 = s.F62:filter(s.F62:with_namespace(s).amt:gt(-73))
s.F64 = s.F63:filter(s.F63:with_namespace(s).amt:gt(-74))
local fl = s.F64:with_namespace(s)
local o = s.F64:with_namespace(O)
o.identifier = fl.id.key[1]
o.bn = person(fl.bk).name
o.s = fl.amt:sum{by = fl.g}:at(fl.g)
return o
