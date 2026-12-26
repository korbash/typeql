-- The branch itself declares a reference to the union that contains the
-- objects of its own history.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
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
Live:declare("party", tq.one_of{s.AnyDeal, User} | nil)
Live:declare("amount", tq.Integer)
s.Deals = tq.one_of{Live, State("deleted")}
s.AnyDeal = s.Deals:known()
local H = s.Deals
s.Party = tq.one_of{s.AnyDeal, User}
local P = s.Party
P.number = P:case{{P:is(s.AnyDeal), s.AnyDeal.id.key[1]}, {P:is(User), User.id.key[1]}}
local t = tq.catalog{schema = H, rows = {
  {ID = 1, REVISION = 1, VERSION = 1, KIND = "user", PARTY = 1, AMOUNT = 10},
  {ID = 2, REVISION = 1, VERSION = 1, KIND = "deal", PARTY = 1, AMOUNT = 20},
  {ID = 3, REVISION = 1, VERSION = 1, KIND = "deal", PARTY = 3, AMOUNT = 30},
  {ID = 4, REVISION = 1, VERSION = 1, AMOUNT = 40}}}
t.ID = H.key.id.key[1]
t.REVISION = H.revision
t.VERSION = H.version
t.KIND = H:case{{H.party:is(s.AnyDeal), "deal"}, {H.party:is(User), "user"}}
t.PARTY = H.party.number
t.AMOUNT = H.amount
dwh.DEALS = t
s.Deal = H:current()
local D = s.Deal
P.deal_amount = P:case{{P:is(D), D.amount}}
local out = D:with_namespace(tq.file_namespace("output"))
out.n = D.id.key[1]
out.party_amount = D.party.deal_amount
out.party_name = D.party.name
return out
