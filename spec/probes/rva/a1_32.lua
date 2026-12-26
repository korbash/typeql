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
local o = D:with_namespace(O)
o.identifier = d.id.key[1]
local e = D:case{{d.id.key[1]:gt(4), "base"}, default = "B"}
local rq1 = D:case{{d.id.key[1]:lte(1), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq1:is(P), rq1.name:coalesce(e)}, {rq1:is(Q), rq1.lbl:coalesce(e:lower())}, default = e:upper()}
local rq2 = D:case{{d.id.key[1]:lte(2), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq2:is(P), rq2.name:coalesce(e)}, {rq2:is(Q), rq2.lbl:coalesce(e:lower())}, default = e:upper()}
local rq3 = D:case{{d.id.key[1]:lte(3), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq3:is(P), rq3.name:coalesce(e)}, {rq3:is(Q), rq3.lbl:coalesce(e:lower())}, default = e:upper()}
local rq4 = D:case{{d.id.key[1]:lte(4), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq4:is(P), rq4.name:coalesce(e)}, {rq4:is(Q), rq4.lbl:coalesce(e:lower())}, default = e:upper()}
local rq5 = D:case{{d.id.key[1]:lte(5), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq5:is(P), rq5.name:coalesce(e)}, {rq5:is(Q), rq5.lbl:coalesce(e:lower())}, default = e:upper()}
local rq6 = D:case{{d.id.key[1]:lte(6), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq6:is(P), rq6.name:coalesce(e)}, {rq6:is(Q), rq6.lbl:coalesce(e:lower())}, default = e:upper()}
local rq7 = D:case{{d.id.key[1]:lte(7), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq7:is(P), rq7.name:coalesce(e)}, {rq7:is(Q), rq7.lbl:coalesce(e:lower())}, default = e:upper()}
local rq8 = D:case{{d.id.key[1]:lte(0), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq8:is(P), rq8.name:coalesce(e)}, {rq8:is(Q), rq8.lbl:coalesce(e:lower())}, default = e:upper()}
local rq9 = D:case{{d.id.key[1]:lte(1), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq9:is(P), rq9.name:coalesce(e)}, {rq9:is(Q), rq9.lbl:coalesce(e:lower())}, default = e:upper()}
local rq10 = D:case{{d.id.key[1]:lte(2), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq10:is(P), rq10.name:coalesce(e)}, {rq10:is(Q), rq10.lbl:coalesce(e:lower())}, default = e:upper()}
local rq11 = D:case{{d.id.key[1]:lte(3), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq11:is(P), rq11.name:coalesce(e)}, {rq11:is(Q), rq11.lbl:coalesce(e:lower())}, default = e:upper()}
local rq12 = D:case{{d.id.key[1]:lte(4), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq12:is(P), rq12.name:coalesce(e)}, {rq12:is(Q), rq12.lbl:coalesce(e:lower())}, default = e:upper()}
local rq13 = D:case{{d.id.key[1]:lte(5), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq13:is(P), rq13.name:coalesce(e)}, {rq13:is(Q), rq13.lbl:coalesce(e:lower())}, default = e:upper()}
local rq14 = D:case{{d.id.key[1]:lte(6), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq14:is(P), rq14.name:coalesce(e)}, {rq14:is(Q), rq14.lbl:coalesce(e:lower())}, default = e:upper()}
local rq15 = D:case{{d.id.key[1]:lte(7), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq15:is(P), rq15.name:coalesce(e)}, {rq15:is(Q), rq15.lbl:coalesce(e:lower())}, default = e:upper()}
local rq16 = D:case{{d.id.key[1]:lte(0), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq16:is(P), rq16.name:coalesce(e)}, {rq16:is(Q), rq16.lbl:coalesce(e:lower())}, default = e:upper()}
local rq17 = D:case{{d.id.key[1]:lte(1), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq17:is(P), rq17.name:coalesce(e)}, {rq17:is(Q), rq17.lbl:coalesce(e:lower())}, default = e:upper()}
local rq18 = D:case{{d.id.key[1]:lte(2), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq18:is(P), rq18.name:coalesce(e)}, {rq18:is(Q), rq18.lbl:coalesce(e:lower())}, default = e:upper()}
local rq19 = D:case{{d.id.key[1]:lte(3), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq19:is(P), rq19.name:coalesce(e)}, {rq19:is(Q), rq19.lbl:coalesce(e:lower())}, default = e:upper()}
local rq20 = D:case{{d.id.key[1]:lte(4), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq20:is(P), rq20.name:coalesce(e)}, {rq20:is(Q), rq20.lbl:coalesce(e:lower())}, default = e:upper()}
local rq21 = D:case{{d.id.key[1]:lte(5), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq21:is(P), rq21.name:coalesce(e)}, {rq21:is(Q), rq21.lbl:coalesce(e:lower())}, default = e:upper()}
local rq22 = D:case{{d.id.key[1]:lte(6), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq22:is(P), rq22.name:coalesce(e)}, {rq22:is(Q), rq22.lbl:coalesce(e:lower())}, default = e:upper()}
local rq23 = D:case{{d.id.key[1]:lte(7), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq23:is(P), rq23.name:coalesce(e)}, {rq23:is(Q), rq23.lbl:coalesce(e:lower())}, default = e:upper()}
local rq24 = D:case{{d.id.key[1]:lte(0), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq24:is(P), rq24.name:coalesce(e)}, {rq24:is(Q), rq24.lbl:coalesce(e:lower())}, default = e:upper()}
local rq25 = D:case{{d.id.key[1]:lte(1), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq25:is(P), rq25.name:coalesce(e)}, {rq25:is(Q), rq25.lbl:coalesce(e:lower())}, default = e:upper()}
local rq26 = D:case{{d.id.key[1]:lte(2), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq26:is(P), rq26.name:coalesce(e)}, {rq26:is(Q), rq26.lbl:coalesce(e:lower())}, default = e:upper()}
local rq27 = D:case{{d.id.key[1]:lte(3), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq27:is(P), rq27.name:coalesce(e)}, {rq27:is(Q), rq27.lbl:coalesce(e:lower())}, default = e:upper()}
local rq28 = D:case{{d.id.key[1]:lte(4), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq28:is(P), rq28.name:coalesce(e)}, {rq28:is(Q), rq28.lbl:coalesce(e:lower())}, default = e:upper()}
local rq29 = D:case{{d.id.key[1]:lte(5), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq29:is(P), rq29.name:coalesce(e)}, {rq29:is(Q), rq29.lbl:coalesce(e:lower())}, default = e:upper()}
local rq30 = D:case{{d.id.key[1]:lte(6), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq30:is(P), rq30.name:coalesce(e)}, {rq30:is(Q), rq30.lbl:coalesce(e:lower())}, default = e:upper()}
local rq31 = D:case{{d.id.key[1]:lte(7), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq31:is(P), rq31.name:coalesce(e)}, {rq31:is(Q), rq31.lbl:coalesce(e:lower())}, default = e:upper()}
local rq32 = D:case{{d.id.key[1]:lte(0), person(d.bk)}, default = qref(d.sk)}
e = D:case{{rq32:is(P), rq32.name:coalesce(e)}, {rq32:is(Q), rq32.lbl:coalesce(e:lower())}, default = e:upper()}
o.x = e
return o
