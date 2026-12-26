local s = tq.use("union_promise")
-- Branches of a history promise different selections for one field: the
-- first both of them, the second one, the third the other.
local O = tq.file_namespace("output")
tq.use(O)
tq.set_default_namespace(O)
local State = tq.history{id = tq.Integer, revision = tq.Integer}
local A, B, C = State(1), State(2), State(3)
A:declare("who", s.German & s.Vip)
B:declare("who", s.German)
C:declare("who", s.Vip | nil)
O.Visits = tq.one_of{A, B, C, State("deleted")}
local H = O.Visits
local t = tq.catalog{schema = H, rows = {
  {ID = 1, REVISION = 1, VERSION = 1, WHO = 1},
  {ID = 2, REVISION = 1, VERSION = 2, WHO = 1},
  {ID = 3, REVISION = 1, VERSION = 2, WHO = 2},
  {ID = 4, REVISION = 1, VERSION = 3, WHO = 3},
  {ID = 5, REVISION = 1, VERSION = 3},
  {ID = 6, REVISION = 1, VERSION = 1, WHO = 1},
  {ID = 6, REVISION = 2}}}
t.ID = H.key.id.key[1]
t.REVISION = H.revision
t.VERSION = H.version
t.WHO = H.who.id.key[1]
O.VISITS = t
O.Visit = H:current()
local V = O.Visit
local out = V:with_namespace(tq.file_namespace("report"))
out.n = V.id.key[1]
out.tax = V.who.tax
out.bonus = V.who.bonus
return out
