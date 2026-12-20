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
local function ordref(k) return r.id.key[1]:inverse(k):with_namespace(s) end
s.F = D:filter(d.amt:gt(-5))
local fl = s.F:with_namespace(s)
local e = s.F:case{{fl.id.key[1]:gt(4), "base"}, default = "B"}
local rq1 = s.F:case{{fl.id.key[1]:lte(1), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq1:is(P), e:upper()}, {rq1:is(Q), e:lower()}, default = e}
local rq2 = s.F:case{{fl.id.key[1]:lte(2), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq2:is(P), e:upper()}, {rq2:is(Q), e:lower()}, default = e}
local rq3 = s.F:case{{fl.id.key[1]:lte(3), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq3:is(P), e:upper()}, {rq3:is(Q), e:lower()}, default = e}
local rq4 = s.F:case{{fl.id.key[1]:lte(4), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq4:is(P), e:upper()}, {rq4:is(Q), e:lower()}, default = e}
local rq5 = s.F:case{{fl.id.key[1]:lte(5), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq5:is(P), e:upper()}, {rq5:is(Q), e:lower()}, default = e}
local rq6 = s.F:case{{fl.id.key[1]:lte(6), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq6:is(P), e:upper()}, {rq6:is(Q), e:lower()}, default = e}
local rq7 = s.F:case{{fl.id.key[1]:lte(7), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq7:is(P), e:upper()}, {rq7:is(Q), e:lower()}, default = e}
local rq8 = s.F:case{{fl.id.key[1]:lte(0), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq8:is(P), e:upper()}, {rq8:is(Q), e:lower()}, default = e}
local rq9 = s.F:case{{fl.id.key[1]:lte(1), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq9:is(P), e:upper()}, {rq9:is(Q), e:lower()}, default = e}
local rq10 = s.F:case{{fl.id.key[1]:lte(2), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq10:is(P), e:upper()}, {rq10:is(Q), e:lower()}, default = e}
local rq11 = s.F:case{{fl.id.key[1]:lte(3), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq11:is(P), e:upper()}, {rq11:is(Q), e:lower()}, default = e}
local rq12 = s.F:case{{fl.id.key[1]:lte(4), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq12:is(P), e:upper()}, {rq12:is(Q), e:lower()}, default = e}
local rq13 = s.F:case{{fl.id.key[1]:lte(5), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq13:is(P), e:upper()}, {rq13:is(Q), e:lower()}, default = e}
local rq14 = s.F:case{{fl.id.key[1]:lte(6), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq14:is(P), e:upper()}, {rq14:is(Q), e:lower()}, default = e}
local rq15 = s.F:case{{fl.id.key[1]:lte(7), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq15:is(P), e:upper()}, {rq15:is(Q), e:lower()}, default = e}
local rq16 = s.F:case{{fl.id.key[1]:lte(0), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq16:is(P), e:upper()}, {rq16:is(Q), e:lower()}, default = e}
local rq17 = s.F:case{{fl.id.key[1]:lte(1), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq17:is(P), e:upper()}, {rq17:is(Q), e:lower()}, default = e}
local rq18 = s.F:case{{fl.id.key[1]:lte(2), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq18:is(P), e:upper()}, {rq18:is(Q), e:lower()}, default = e}
local rq19 = s.F:case{{fl.id.key[1]:lte(3), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq19:is(P), e:upper()}, {rq19:is(Q), e:lower()}, default = e}
local rq20 = s.F:case{{fl.id.key[1]:lte(4), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq20:is(P), e:upper()}, {rq20:is(Q), e:lower()}, default = e}
local rq21 = s.F:case{{fl.id.key[1]:lte(5), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq21:is(P), e:upper()}, {rq21:is(Q), e:lower()}, default = e}
local rq22 = s.F:case{{fl.id.key[1]:lte(6), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq22:is(P), e:upper()}, {rq22:is(Q), e:lower()}, default = e}
local rq23 = s.F:case{{fl.id.key[1]:lte(7), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq23:is(P), e:upper()}, {rq23:is(Q), e:lower()}, default = e}
local rq24 = s.F:case{{fl.id.key[1]:lte(0), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq24:is(P), e:upper()}, {rq24:is(Q), e:lower()}, default = e}
local rq25 = s.F:case{{fl.id.key[1]:lte(1), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq25:is(P), e:upper()}, {rq25:is(Q), e:lower()}, default = e}
local rq26 = s.F:case{{fl.id.key[1]:lte(2), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq26:is(P), e:upper()}, {rq26:is(Q), e:lower()}, default = e}
local rq27 = s.F:case{{fl.id.key[1]:lte(3), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq27:is(P), e:upper()}, {rq27:is(Q), e:lower()}, default = e}
local rq28 = s.F:case{{fl.id.key[1]:lte(4), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq28:is(P), e:upper()}, {rq28:is(Q), e:lower()}, default = e}
local rq29 = s.F:case{{fl.id.key[1]:lte(5), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq29:is(P), e:upper()}, {rq29:is(Q), e:lower()}, default = e}
local rq30 = s.F:case{{fl.id.key[1]:lte(6), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq30:is(P), e:upper()}, {rq30:is(Q), e:lower()}, default = e}
local rq31 = s.F:case{{fl.id.key[1]:lte(7), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq31:is(P), e:upper()}, {rq31:is(Q), e:lower()}, default = e}
local rq32 = s.F:case{{fl.id.key[1]:lte(0), person(fl.bk)}, default = qref(fl.sk)}
e = s.F:case{{rq32:is(P), e:upper()}, {rq32:is(Q), e:lower()}, default = e}
s.G = s.F:filter(e:ne("b"))
local o = s.G:with_namespace(O)
o.identifier = s.G:with_namespace(s).id.key[1]
o.x = e
return o
