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
s.Part0 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(1)))
s.Part1 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(2)))
s.Part2 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(3)))
s.Part3 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(1)))
s.Part4 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(2)))
s.Part5 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(3)))
s.Part6 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(1)))
s.Part7 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(2)))
s.Part8 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(3)))
s.Part9 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(1)))
s.Part10 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(2)))
s.Part11 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(3)))
s.Part12 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(1)))
s.Part13 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(2)))
s.Part14 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(3)))
s.Part15 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(1)))
s.Part16 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(2)))
s.Part17 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(3)))
s.Part18 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(1)))
s.Part19 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(2)))
s.Part20 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(3)))
s.Part21 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(1)))
s.Part22 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(2)))
s.Part23 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(3)))
s.Part24 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(1)))
s.Part25 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(2)))
s.Part26 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(3)))
s.Part27 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(1)))
s.Part28 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(2)))
s.Part29 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(3)))
s.Part30 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(1)))
s.Part31 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(2)))
s.Part32 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(3)))
s.Part33 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(1)))
s.Part34 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(2)))
s.Part35 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(3)))
s.Part36 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(1)))
s.Part37 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(2)))
s.Part38 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(3)))
s.Part39 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(1)))
s.Part40 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(2)))
s.Part41 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(3)))
s.Part42 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(1)))
s.Part43 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(2)))
s.Part44 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(3)))
s.Part45 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(1)))
s.Part46 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(2)))
s.Part47 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(3)))
s.Part48 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(1)))
s.Part49 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(2)))
s.Part50 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(3)))
s.Part51 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(1)))
s.Part52 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(2)))
s.Part53 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(3)))
s.Part54 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(1)))
s.Part55 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(2)))
s.Part56 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(3)))
s.Part57 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(1)))
s.Part58 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(2)))
s.Part59 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(3)))
s.Part60 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(1)))
s.Part61 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(2)))
s.Part62 = P:filter(p.tier:eq(1):and_(p.id.key[1]:gte(3)))
s.Part63 = P:filter(p.tier:eq(2):and_(p.id.key[1]:gte(1)))
s.All = tq.one_of{s.Part0, s.Part1, s.Part2, s.Part3, s.Part4, s.Part5, s.Part6, s.Part7, s.Part8, s.Part9, s.Part10, s.Part11, s.Part12, s.Part13, s.Part14, s.Part15, s.Part16, s.Part17, s.Part18, s.Part19, s.Part20, s.Part21, s.Part22, s.Part23, s.Part24, s.Part25, s.Part26, s.Part27, s.Part28, s.Part29, s.Part30, s.Part31, s.Part32, s.Part33, s.Part34, s.Part35, s.Part36, s.Part37, s.Part38, s.Part39, s.Part40, s.Part41, s.Part42, s.Part43, s.Part44, s.Part45, s.Part46, s.Part47, s.Part48, s.Part49, s.Part50, s.Part51, s.Part52, s.Part53, s.Part54, s.Part55, s.Part56, s.Part57, s.Part58, s.Part59, s.Part60, s.Part61, s.Part62, s.Part63}
local o = D:with_namespace(O)
o.identifier = d.id.key[1]
o.m = buyer:is(s.All)
o.n = D:case{{buyer:is(s.All), buyer.name}}
return o
