-- One branch of a history promises a known user of either of two
-- selections: the expected ones, without a state, or those numbered over 6.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local UserState = tq.history{id = tq.Integer, revision = tq.Integer}
local U1 = UserState(1)
U1:declare("name", tq.String)
s.Users = tq.one_of{U1, UserState("deleted")}
local u = tq.catalog{schema = s.Users, rows = {
  {ID = 5, REVISION = 1, VERSION = 1, NAME = "five"},
  {ID = 8, REVISION = 1, VERSION = 1, NAME = "eight"}}}
u.ID = s.Users.key.id.key[1]
u.REVISION = s.Users.revision
u.VERSION = s.Users.version
u.NAME = s.Users.name
dwh.USERS = u
s.User = s.Users:current()
s.Known = s.Users:known()
local K = s.Known
s.Expected = K:filter(K.latest:is())
s.Late = K:filter(K.id.key[1]:gt(6))
s.Expected.waiting = true
s.Late.excess = K.id.key[1] - 6
local DealState = tq.history{id = tq.Integer, revision = tq.Integer}
local D1 = DealState(1)
D1:declare("buyer", s.Expected | s.Late)
s.Deals = tq.one_of{D1, DealState("deleted")}
local H = s.Deals
-- User 4 has no state, 8 has one and 9 is over 6 without a state.
local t = tq.catalog{schema = H, rows = {
  {ID = 1, REVISION = 1, VERSION = 1, BUYER = 4},
  {ID = 2, REVISION = 1, VERSION = 1, BUYER = 8},
  {ID = 3, REVISION = 1, VERSION = 1, BUYER = 9}}}
t.ID = H.key.id.key[1]
t.REVISION = H.revision
t.VERSION = H.version
t.BUYER = H.buyer.id.key[1]
dwh.DEALS = t
s.Deal = H:current()
local out = s.Deal:with_namespace(tq.file_namespace("output"))
out.n = s.Deal.id.key[1]
out.waiting = s.Deal.buyer.waiting
out.excess = s.Deal.buyer.excess
out.name = s.Deal.buyer.name
return out
