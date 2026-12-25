-- A deal names its parent deal or, without one, its buyer. The party is a
-- fact of the union of the deals themselves and the users: deal 1 and
-- user 1 share the number and are different facts.
local s = tq.namespace("union_self")
local dwh = tq.namespace("union_self_storage")
tq.use(s)
tq.set_default_namespace(s)
s.User = tq.dimension{key = tq.Integer}
local User = s.User
User:declare("name", tq.String)
local u = tq.catalog{schema = User, rows = {{ID = 1, NAME = "ann"}, {ID = 2, NAME = "bob"}}}
u.ID = User.id.key[1]
u.NAME = User.name
dwh.USERS = u

local State = tq.history{id = tq.Integer, revision = tq.Integer}
local Live = State(1)
Live:declare("buyer", User | nil)
Live:declare("parent", s.AnyDeal | nil)
Live:declare("amount", tq.Integer)
s.Deals = tq.one_of{Live, State("deleted")}
s.AnyDeal = s.Deals:known()
local H = s.Deals
-- Deal 4 names itself, deal 5 a deal that has no state, deal 7 a deleted one.
local t = tq.catalog{schema = H, rows = {
  {ID = 1, REVISION = 1, VERSION = 1, BUYER = 1, AMOUNT = 10},
  {ID = 2, REVISION = 1, VERSION = 1, BUYER = 2, AMOUNT = 15},
  {ID = 2, REVISION = 2, VERSION = 1, BUYER = 2, PARENT = 1, AMOUNT = 20},
  {ID = 3, REVISION = 1, VERSION = 1, PARENT = 2, AMOUNT = 30},
  {ID = 4, REVISION = 1, VERSION = 1, BUYER = 1, PARENT = 4, AMOUNT = 40},
  {ID = 5, REVISION = 1, VERSION = 1, BUYER = 2, PARENT = 9, AMOUNT = 50},
  {ID = 6, REVISION = 1, VERSION = 1, AMOUNT = 60},
  {ID = 7, REVISION = 1, VERSION = 1, BUYER = 1, PARENT = 8, AMOUNT = 70},
  {ID = 8, REVISION = 1, VERSION = 1, BUYER = 2, AMOUNT = 80},
  {ID = 8, REVISION = 2}}}
t.ID = H.key.id.key[1]
t.REVISION = H.revision
t.VERSION = H.version
t.BUYER = H.buyer.id.key[1]
t.PARENT = H.parent.id.key[1]
t.AMOUNT = H.amount
dwh.DEALS = t

s.Deal = H:current()
local D = s.Deal
D.party = D.parent:is_not():choose(D.parent, D.buyer)
s.Party = tq.one_of{s.AnyDeal, User}
local P = s.Party
P.deal_amount = P:case{{P:is(D), D.amount}}
P.next = P:case{{P:is(D), D.party}}
