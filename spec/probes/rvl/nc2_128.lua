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
local e = D:case{{d.id.key[1]:gt(4), "base"}, default = "B"}
local rq1 = D:case{{d.id.key[1]:lte(1), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq1:is(P), e:upper()}, {rq1:is(Q), e:lower()}, default = e}
local rq2 = D:case{{d.id.key[1]:lte(2), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq2:is(P), e:upper()}, {rq2:is(Q), e:lower()}, default = e}
local rq3 = D:case{{d.id.key[1]:lte(3), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq3:is(P), e:upper()}, {rq3:is(Q), e:lower()}, default = e}
local rq4 = D:case{{d.id.key[1]:lte(4), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq4:is(P), e:upper()}, {rq4:is(Q), e:lower()}, default = e}
local rq5 = D:case{{d.id.key[1]:lte(5), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq5:is(P), e:upper()}, {rq5:is(Q), e:lower()}, default = e}
local rq6 = D:case{{d.id.key[1]:lte(6), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq6:is(P), e:upper()}, {rq6:is(Q), e:lower()}, default = e}
local rq7 = D:case{{d.id.key[1]:lte(7), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq7:is(P), e:upper()}, {rq7:is(Q), e:lower()}, default = e}
local rq8 = D:case{{d.id.key[1]:lte(0), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq8:is(P), e:upper()}, {rq8:is(Q), e:lower()}, default = e}
local rq9 = D:case{{d.id.key[1]:lte(1), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq9:is(P), e:upper()}, {rq9:is(Q), e:lower()}, default = e}
local rq10 = D:case{{d.id.key[1]:lte(2), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq10:is(P), e:upper()}, {rq10:is(Q), e:lower()}, default = e}
local rq11 = D:case{{d.id.key[1]:lte(3), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq11:is(P), e:upper()}, {rq11:is(Q), e:lower()}, default = e}
local rq12 = D:case{{d.id.key[1]:lte(4), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq12:is(P), e:upper()}, {rq12:is(Q), e:lower()}, default = e}
local rq13 = D:case{{d.id.key[1]:lte(5), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq13:is(P), e:upper()}, {rq13:is(Q), e:lower()}, default = e}
local rq14 = D:case{{d.id.key[1]:lte(6), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq14:is(P), e:upper()}, {rq14:is(Q), e:lower()}, default = e}
local rq15 = D:case{{d.id.key[1]:lte(7), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq15:is(P), e:upper()}, {rq15:is(Q), e:lower()}, default = e}
local rq16 = D:case{{d.id.key[1]:lte(0), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq16:is(P), e:upper()}, {rq16:is(Q), e:lower()}, default = e}
local rq17 = D:case{{d.id.key[1]:lte(1), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq17:is(P), e:upper()}, {rq17:is(Q), e:lower()}, default = e}
local rq18 = D:case{{d.id.key[1]:lte(2), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq18:is(P), e:upper()}, {rq18:is(Q), e:lower()}, default = e}
local rq19 = D:case{{d.id.key[1]:lte(3), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq19:is(P), e:upper()}, {rq19:is(Q), e:lower()}, default = e}
local rq20 = D:case{{d.id.key[1]:lte(4), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq20:is(P), e:upper()}, {rq20:is(Q), e:lower()}, default = e}
local rq21 = D:case{{d.id.key[1]:lte(5), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq21:is(P), e:upper()}, {rq21:is(Q), e:lower()}, default = e}
local rq22 = D:case{{d.id.key[1]:lte(6), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq22:is(P), e:upper()}, {rq22:is(Q), e:lower()}, default = e}
local rq23 = D:case{{d.id.key[1]:lte(7), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq23:is(P), e:upper()}, {rq23:is(Q), e:lower()}, default = e}
local rq24 = D:case{{d.id.key[1]:lte(0), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq24:is(P), e:upper()}, {rq24:is(Q), e:lower()}, default = e}
local rq25 = D:case{{d.id.key[1]:lte(1), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq25:is(P), e:upper()}, {rq25:is(Q), e:lower()}, default = e}
local rq26 = D:case{{d.id.key[1]:lte(2), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq26:is(P), e:upper()}, {rq26:is(Q), e:lower()}, default = e}
local rq27 = D:case{{d.id.key[1]:lte(3), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq27:is(P), e:upper()}, {rq27:is(Q), e:lower()}, default = e}
local rq28 = D:case{{d.id.key[1]:lte(4), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq28:is(P), e:upper()}, {rq28:is(Q), e:lower()}, default = e}
local rq29 = D:case{{d.id.key[1]:lte(5), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq29:is(P), e:upper()}, {rq29:is(Q), e:lower()}, default = e}
local rq30 = D:case{{d.id.key[1]:lte(6), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq30:is(P), e:upper()}, {rq30:is(Q), e:lower()}, default = e}
local rq31 = D:case{{d.id.key[1]:lte(7), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq31:is(P), e:upper()}, {rq31:is(Q), e:lower()}, default = e}
local rq32 = D:case{{d.id.key[1]:lte(0), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq32:is(P), e:upper()}, {rq32:is(Q), e:lower()}, default = e}
local rq33 = D:case{{d.id.key[1]:lte(1), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq33:is(P), e:upper()}, {rq33:is(Q), e:lower()}, default = e}
local rq34 = D:case{{d.id.key[1]:lte(2), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq34:is(P), e:upper()}, {rq34:is(Q), e:lower()}, default = e}
local rq35 = D:case{{d.id.key[1]:lte(3), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq35:is(P), e:upper()}, {rq35:is(Q), e:lower()}, default = e}
local rq36 = D:case{{d.id.key[1]:lte(4), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq36:is(P), e:upper()}, {rq36:is(Q), e:lower()}, default = e}
local rq37 = D:case{{d.id.key[1]:lte(5), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq37:is(P), e:upper()}, {rq37:is(Q), e:lower()}, default = e}
local rq38 = D:case{{d.id.key[1]:lte(6), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq38:is(P), e:upper()}, {rq38:is(Q), e:lower()}, default = e}
local rq39 = D:case{{d.id.key[1]:lte(7), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq39:is(P), e:upper()}, {rq39:is(Q), e:lower()}, default = e}
local rq40 = D:case{{d.id.key[1]:lte(0), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq40:is(P), e:upper()}, {rq40:is(Q), e:lower()}, default = e}
local rq41 = D:case{{d.id.key[1]:lte(1), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq41:is(P), e:upper()}, {rq41:is(Q), e:lower()}, default = e}
local rq42 = D:case{{d.id.key[1]:lte(2), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq42:is(P), e:upper()}, {rq42:is(Q), e:lower()}, default = e}
local rq43 = D:case{{d.id.key[1]:lte(3), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq43:is(P), e:upper()}, {rq43:is(Q), e:lower()}, default = e}
local rq44 = D:case{{d.id.key[1]:lte(4), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq44:is(P), e:upper()}, {rq44:is(Q), e:lower()}, default = e}
local rq45 = D:case{{d.id.key[1]:lte(5), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq45:is(P), e:upper()}, {rq45:is(Q), e:lower()}, default = e}
local rq46 = D:case{{d.id.key[1]:lte(6), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq46:is(P), e:upper()}, {rq46:is(Q), e:lower()}, default = e}
local rq47 = D:case{{d.id.key[1]:lte(7), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq47:is(P), e:upper()}, {rq47:is(Q), e:lower()}, default = e}
local rq48 = D:case{{d.id.key[1]:lte(0), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq48:is(P), e:upper()}, {rq48:is(Q), e:lower()}, default = e}
local rq49 = D:case{{d.id.key[1]:lte(1), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq49:is(P), e:upper()}, {rq49:is(Q), e:lower()}, default = e}
local rq50 = D:case{{d.id.key[1]:lte(2), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq50:is(P), e:upper()}, {rq50:is(Q), e:lower()}, default = e}
local rq51 = D:case{{d.id.key[1]:lte(3), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq51:is(P), e:upper()}, {rq51:is(Q), e:lower()}, default = e}
local rq52 = D:case{{d.id.key[1]:lte(4), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq52:is(P), e:upper()}, {rq52:is(Q), e:lower()}, default = e}
local rq53 = D:case{{d.id.key[1]:lte(5), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq53:is(P), e:upper()}, {rq53:is(Q), e:lower()}, default = e}
local rq54 = D:case{{d.id.key[1]:lte(6), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq54:is(P), e:upper()}, {rq54:is(Q), e:lower()}, default = e}
local rq55 = D:case{{d.id.key[1]:lte(7), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq55:is(P), e:upper()}, {rq55:is(Q), e:lower()}, default = e}
local rq56 = D:case{{d.id.key[1]:lte(0), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq56:is(P), e:upper()}, {rq56:is(Q), e:lower()}, default = e}
local rq57 = D:case{{d.id.key[1]:lte(1), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq57:is(P), e:upper()}, {rq57:is(Q), e:lower()}, default = e}
local rq58 = D:case{{d.id.key[1]:lte(2), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq58:is(P), e:upper()}, {rq58:is(Q), e:lower()}, default = e}
local rq59 = D:case{{d.id.key[1]:lte(3), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq59:is(P), e:upper()}, {rq59:is(Q), e:lower()}, default = e}
local rq60 = D:case{{d.id.key[1]:lte(4), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq60:is(P), e:upper()}, {rq60:is(Q), e:lower()}, default = e}
local rq61 = D:case{{d.id.key[1]:lte(5), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq61:is(P), e:upper()}, {rq61:is(Q), e:lower()}, default = e}
local rq62 = D:case{{d.id.key[1]:lte(6), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq62:is(P), e:upper()}, {rq62:is(Q), e:lower()}, default = e}
local rq63 = D:case{{d.id.key[1]:lte(7), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq63:is(P), e:upper()}, {rq63:is(Q), e:lower()}, default = e}
local rq64 = D:case{{d.id.key[1]:lte(0), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq64:is(P), e:upper()}, {rq64:is(Q), e:lower()}, default = e}
local rq65 = D:case{{d.id.key[1]:lte(1), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq65:is(P), e:upper()}, {rq65:is(Q), e:lower()}, default = e}
local rq66 = D:case{{d.id.key[1]:lte(2), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq66:is(P), e:upper()}, {rq66:is(Q), e:lower()}, default = e}
local rq67 = D:case{{d.id.key[1]:lte(3), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq67:is(P), e:upper()}, {rq67:is(Q), e:lower()}, default = e}
local rq68 = D:case{{d.id.key[1]:lte(4), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq68:is(P), e:upper()}, {rq68:is(Q), e:lower()}, default = e}
local rq69 = D:case{{d.id.key[1]:lte(5), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq69:is(P), e:upper()}, {rq69:is(Q), e:lower()}, default = e}
local rq70 = D:case{{d.id.key[1]:lte(6), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq70:is(P), e:upper()}, {rq70:is(Q), e:lower()}, default = e}
local rq71 = D:case{{d.id.key[1]:lte(7), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq71:is(P), e:upper()}, {rq71:is(Q), e:lower()}, default = e}
local rq72 = D:case{{d.id.key[1]:lte(0), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq72:is(P), e:upper()}, {rq72:is(Q), e:lower()}, default = e}
local rq73 = D:case{{d.id.key[1]:lte(1), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq73:is(P), e:upper()}, {rq73:is(Q), e:lower()}, default = e}
local rq74 = D:case{{d.id.key[1]:lte(2), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq74:is(P), e:upper()}, {rq74:is(Q), e:lower()}, default = e}
local rq75 = D:case{{d.id.key[1]:lte(3), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq75:is(P), e:upper()}, {rq75:is(Q), e:lower()}, default = e}
local rq76 = D:case{{d.id.key[1]:lte(4), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq76:is(P), e:upper()}, {rq76:is(Q), e:lower()}, default = e}
local rq77 = D:case{{d.id.key[1]:lte(5), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq77:is(P), e:upper()}, {rq77:is(Q), e:lower()}, default = e}
local rq78 = D:case{{d.id.key[1]:lte(6), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq78:is(P), e:upper()}, {rq78:is(Q), e:lower()}, default = e}
local rq79 = D:case{{d.id.key[1]:lte(7), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq79:is(P), e:upper()}, {rq79:is(Q), e:lower()}, default = e}
local rq80 = D:case{{d.id.key[1]:lte(0), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq80:is(P), e:upper()}, {rq80:is(Q), e:lower()}, default = e}
local rq81 = D:case{{d.id.key[1]:lte(1), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq81:is(P), e:upper()}, {rq81:is(Q), e:lower()}, default = e}
local rq82 = D:case{{d.id.key[1]:lte(2), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq82:is(P), e:upper()}, {rq82:is(Q), e:lower()}, default = e}
local rq83 = D:case{{d.id.key[1]:lte(3), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq83:is(P), e:upper()}, {rq83:is(Q), e:lower()}, default = e}
local rq84 = D:case{{d.id.key[1]:lte(4), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq84:is(P), e:upper()}, {rq84:is(Q), e:lower()}, default = e}
local rq85 = D:case{{d.id.key[1]:lte(5), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq85:is(P), e:upper()}, {rq85:is(Q), e:lower()}, default = e}
local rq86 = D:case{{d.id.key[1]:lte(6), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq86:is(P), e:upper()}, {rq86:is(Q), e:lower()}, default = e}
local rq87 = D:case{{d.id.key[1]:lte(7), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq87:is(P), e:upper()}, {rq87:is(Q), e:lower()}, default = e}
local rq88 = D:case{{d.id.key[1]:lte(0), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq88:is(P), e:upper()}, {rq88:is(Q), e:lower()}, default = e}
local rq89 = D:case{{d.id.key[1]:lte(1), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq89:is(P), e:upper()}, {rq89:is(Q), e:lower()}, default = e}
local rq90 = D:case{{d.id.key[1]:lte(2), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq90:is(P), e:upper()}, {rq90:is(Q), e:lower()}, default = e}
local rq91 = D:case{{d.id.key[1]:lte(3), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq91:is(P), e:upper()}, {rq91:is(Q), e:lower()}, default = e}
local rq92 = D:case{{d.id.key[1]:lte(4), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq92:is(P), e:upper()}, {rq92:is(Q), e:lower()}, default = e}
local rq93 = D:case{{d.id.key[1]:lte(5), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq93:is(P), e:upper()}, {rq93:is(Q), e:lower()}, default = e}
local rq94 = D:case{{d.id.key[1]:lte(6), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq94:is(P), e:upper()}, {rq94:is(Q), e:lower()}, default = e}
local rq95 = D:case{{d.id.key[1]:lte(7), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq95:is(P), e:upper()}, {rq95:is(Q), e:lower()}, default = e}
local rq96 = D:case{{d.id.key[1]:lte(0), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq96:is(P), e:upper()}, {rq96:is(Q), e:lower()}, default = e}
local rq97 = D:case{{d.id.key[1]:lte(1), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq97:is(P), e:upper()}, {rq97:is(Q), e:lower()}, default = e}
local rq98 = D:case{{d.id.key[1]:lte(2), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq98:is(P), e:upper()}, {rq98:is(Q), e:lower()}, default = e}
local rq99 = D:case{{d.id.key[1]:lte(3), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq99:is(P), e:upper()}, {rq99:is(Q), e:lower()}, default = e}
local rq100 = D:case{{d.id.key[1]:lte(4), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq100:is(P), e:upper()}, {rq100:is(Q), e:lower()}, default = e}
local rq101 = D:case{{d.id.key[1]:lte(5), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq101:is(P), e:upper()}, {rq101:is(Q), e:lower()}, default = e}
local rq102 = D:case{{d.id.key[1]:lte(6), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq102:is(P), e:upper()}, {rq102:is(Q), e:lower()}, default = e}
local rq103 = D:case{{d.id.key[1]:lte(7), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq103:is(P), e:upper()}, {rq103:is(Q), e:lower()}, default = e}
local rq104 = D:case{{d.id.key[1]:lte(0), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq104:is(P), e:upper()}, {rq104:is(Q), e:lower()}, default = e}
local rq105 = D:case{{d.id.key[1]:lte(1), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq105:is(P), e:upper()}, {rq105:is(Q), e:lower()}, default = e}
local rq106 = D:case{{d.id.key[1]:lte(2), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq106:is(P), e:upper()}, {rq106:is(Q), e:lower()}, default = e}
local rq107 = D:case{{d.id.key[1]:lte(3), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq107:is(P), e:upper()}, {rq107:is(Q), e:lower()}, default = e}
local rq108 = D:case{{d.id.key[1]:lte(4), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq108:is(P), e:upper()}, {rq108:is(Q), e:lower()}, default = e}
local rq109 = D:case{{d.id.key[1]:lte(5), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq109:is(P), e:upper()}, {rq109:is(Q), e:lower()}, default = e}
local rq110 = D:case{{d.id.key[1]:lte(6), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq110:is(P), e:upper()}, {rq110:is(Q), e:lower()}, default = e}
local rq111 = D:case{{d.id.key[1]:lte(7), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq111:is(P), e:upper()}, {rq111:is(Q), e:lower()}, default = e}
local rq112 = D:case{{d.id.key[1]:lte(0), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq112:is(P), e:upper()}, {rq112:is(Q), e:lower()}, default = e}
local rq113 = D:case{{d.id.key[1]:lte(1), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq113:is(P), e:upper()}, {rq113:is(Q), e:lower()}, default = e}
local rq114 = D:case{{d.id.key[1]:lte(2), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq114:is(P), e:upper()}, {rq114:is(Q), e:lower()}, default = e}
local rq115 = D:case{{d.id.key[1]:lte(3), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq115:is(P), e:upper()}, {rq115:is(Q), e:lower()}, default = e}
local rq116 = D:case{{d.id.key[1]:lte(4), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq116:is(P), e:upper()}, {rq116:is(Q), e:lower()}, default = e}
local rq117 = D:case{{d.id.key[1]:lte(5), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq117:is(P), e:upper()}, {rq117:is(Q), e:lower()}, default = e}
local rq118 = D:case{{d.id.key[1]:lte(6), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq118:is(P), e:upper()}, {rq118:is(Q), e:lower()}, default = e}
local rq119 = D:case{{d.id.key[1]:lte(7), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq119:is(P), e:upper()}, {rq119:is(Q), e:lower()}, default = e}
local rq120 = D:case{{d.id.key[1]:lte(0), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq120:is(P), e:upper()}, {rq120:is(Q), e:lower()}, default = e}
local rq121 = D:case{{d.id.key[1]:lte(1), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq121:is(P), e:upper()}, {rq121:is(Q), e:lower()}, default = e}
local rq122 = D:case{{d.id.key[1]:lte(2), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq122:is(P), e:upper()}, {rq122:is(Q), e:lower()}, default = e}
local rq123 = D:case{{d.id.key[1]:lte(3), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq123:is(P), e:upper()}, {rq123:is(Q), e:lower()}, default = e}
local rq124 = D:case{{d.id.key[1]:lte(4), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq124:is(P), e:upper()}, {rq124:is(Q), e:lower()}, default = e}
local rq125 = D:case{{d.id.key[1]:lte(5), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq125:is(P), e:upper()}, {rq125:is(Q), e:lower()}, default = e}
local rq126 = D:case{{d.id.key[1]:lte(6), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq126:is(P), e:upper()}, {rq126:is(Q), e:lower()}, default = e}
local rq127 = D:case{{d.id.key[1]:lte(7), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq127:is(P), e:upper()}, {rq127:is(Q), e:lower()}, default = e}
local rq128 = D:case{{d.id.key[1]:lte(0), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq128:is(P), e:upper()}, {rq128:is(Q), e:lower()}, default = e}
o.x = e
return o
