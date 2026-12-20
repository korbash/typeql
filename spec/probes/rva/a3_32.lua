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
local e = d.id.key[1]
local t1 = D:case{{d.id.key[1]:lte(1), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t1.a:is(P), e + t1.b:coalesce(0)}, {t1.a:is(Q), e - t1.b:coalesce(0)}, default = e}
local t2 = D:case{{d.id.key[1]:lte(2), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t2.a:is(P), e + t2.b:coalesce(0)}, {t2.a:is(Q), e - t2.b:coalesce(0)}, default = e}
local t3 = D:case{{d.id.key[1]:lte(3), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t3.a:is(P), e + t3.b:coalesce(0)}, {t3.a:is(Q), e - t3.b:coalesce(0)}, default = e}
local t4 = D:case{{d.id.key[1]:lte(4), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t4.a:is(P), e + t4.b:coalesce(0)}, {t4.a:is(Q), e - t4.b:coalesce(0)}, default = e}
local t5 = D:case{{d.id.key[1]:lte(5), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t5.a:is(P), e + t5.b:coalesce(0)}, {t5.a:is(Q), e - t5.b:coalesce(0)}, default = e}
local t6 = D:case{{d.id.key[1]:lte(6), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t6.a:is(P), e + t6.b:coalesce(0)}, {t6.a:is(Q), e - t6.b:coalesce(0)}, default = e}
local t7 = D:case{{d.id.key[1]:lte(7), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t7.a:is(P), e + t7.b:coalesce(0)}, {t7.a:is(Q), e - t7.b:coalesce(0)}, default = e}
local t8 = D:case{{d.id.key[1]:lte(0), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t8.a:is(P), e + t8.b:coalesce(0)}, {t8.a:is(Q), e - t8.b:coalesce(0)}, default = e}
local t9 = D:case{{d.id.key[1]:lte(1), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t9.a:is(P), e + t9.b:coalesce(0)}, {t9.a:is(Q), e - t9.b:coalesce(0)}, default = e}
local t10 = D:case{{d.id.key[1]:lte(2), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t10.a:is(P), e + t10.b:coalesce(0)}, {t10.a:is(Q), e - t10.b:coalesce(0)}, default = e}
local t11 = D:case{{d.id.key[1]:lte(3), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t11.a:is(P), e + t11.b:coalesce(0)}, {t11.a:is(Q), e - t11.b:coalesce(0)}, default = e}
local t12 = D:case{{d.id.key[1]:lte(4), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t12.a:is(P), e + t12.b:coalesce(0)}, {t12.a:is(Q), e - t12.b:coalesce(0)}, default = e}
local t13 = D:case{{d.id.key[1]:lte(5), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t13.a:is(P), e + t13.b:coalesce(0)}, {t13.a:is(Q), e - t13.b:coalesce(0)}, default = e}
local t14 = D:case{{d.id.key[1]:lte(6), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t14.a:is(P), e + t14.b:coalesce(0)}, {t14.a:is(Q), e - t14.b:coalesce(0)}, default = e}
local t15 = D:case{{d.id.key[1]:lte(7), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t15.a:is(P), e + t15.b:coalesce(0)}, {t15.a:is(Q), e - t15.b:coalesce(0)}, default = e}
local t16 = D:case{{d.id.key[1]:lte(0), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t16.a:is(P), e + t16.b:coalesce(0)}, {t16.a:is(Q), e - t16.b:coalesce(0)}, default = e}
local t17 = D:case{{d.id.key[1]:lte(1), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t17.a:is(P), e + t17.b:coalesce(0)}, {t17.a:is(Q), e - t17.b:coalesce(0)}, default = e}
local t18 = D:case{{d.id.key[1]:lte(2), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t18.a:is(P), e + t18.b:coalesce(0)}, {t18.a:is(Q), e - t18.b:coalesce(0)}, default = e}
local t19 = D:case{{d.id.key[1]:lte(3), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t19.a:is(P), e + t19.b:coalesce(0)}, {t19.a:is(Q), e - t19.b:coalesce(0)}, default = e}
local t20 = D:case{{d.id.key[1]:lte(4), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t20.a:is(P), e + t20.b:coalesce(0)}, {t20.a:is(Q), e - t20.b:coalesce(0)}, default = e}
local t21 = D:case{{d.id.key[1]:lte(5), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t21.a:is(P), e + t21.b:coalesce(0)}, {t21.a:is(Q), e - t21.b:coalesce(0)}, default = e}
local t22 = D:case{{d.id.key[1]:lte(6), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t22.a:is(P), e + t22.b:coalesce(0)}, {t22.a:is(Q), e - t22.b:coalesce(0)}, default = e}
local t23 = D:case{{d.id.key[1]:lte(7), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t23.a:is(P), e + t23.b:coalesce(0)}, {t23.a:is(Q), e - t23.b:coalesce(0)}, default = e}
local t24 = D:case{{d.id.key[1]:lte(0), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t24.a:is(P), e + t24.b:coalesce(0)}, {t24.a:is(Q), e - t24.b:coalesce(0)}, default = e}
local t25 = D:case{{d.id.key[1]:lte(1), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t25.a:is(P), e + t25.b:coalesce(0)}, {t25.a:is(Q), e - t25.b:coalesce(0)}, default = e}
local t26 = D:case{{d.id.key[1]:lte(2), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t26.a:is(P), e + t26.b:coalesce(0)}, {t26.a:is(Q), e - t26.b:coalesce(0)}, default = e}
local t27 = D:case{{d.id.key[1]:lte(3), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t27.a:is(P), e + t27.b:coalesce(0)}, {t27.a:is(Q), e - t27.b:coalesce(0)}, default = e}
local t28 = D:case{{d.id.key[1]:lte(4), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t28.a:is(P), e + t28.b:coalesce(0)}, {t28.a:is(Q), e - t28.b:coalesce(0)}, default = e}
local t29 = D:case{{d.id.key[1]:lte(5), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t29.a:is(P), e + t29.b:coalesce(0)}, {t29.a:is(Q), e - t29.b:coalesce(0)}, default = e}
local t30 = D:case{{d.id.key[1]:lte(6), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t30.a:is(P), e + t30.b:coalesce(0)}, {t30.a:is(Q), e - t30.b:coalesce(0)}, default = e}
local t31 = D:case{{d.id.key[1]:lte(7), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t31.a:is(P), e + t31.b:coalesce(0)}, {t31.a:is(Q), e - t31.b:coalesce(0)}, default = e}
local t32 = D:case{{d.id.key[1]:lte(0), tq.tuple{a = person(d.bk), b = d.g}}, default = tq.tuple{a = qref(d.sk), b = d.amt}}
e = D:case{{t32.a:is(P), e + t32.b:coalesce(0)}, {t32.a:is(Q), e - t32.b:coalesce(0)}, default = e}
o.x = e
return o
