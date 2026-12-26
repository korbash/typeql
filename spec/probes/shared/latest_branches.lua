-- Accounts are the known keys of a history with two live versions, an error
-- branch and deletions. An old account keeps a stamp, a new one a platform.
-- Key a1 ends on version 1 and a2 on version 2; a3 moved from version 1 to
-- version 2 and a4 came back from version 2 to version 1; a5 is deleted, a6
-- ends on an erroneous state and a7 ends on version 1 with a late stamp.
local s = tq.namespace("latest_branches")
local dwh = tq.namespace("latest_branches_storage")
tq.use(s)
tq.set_default_namespace(s)

local State = tq.history{id = tq.String, revision = tq.Integer}
local Old, New, Bad = State(1), State(2), State("error")
Old:declare("stamp", tq.Integer)
Old:declare("label", tq.String | nil)
New:declare("platform", tq.String)
New:declare("label", tq.String)
Bad:declare("stamp", tq.Integer | nil)
Bad:declare("platform", tq.String | nil)
Bad:declare("label", tq.String | nil)
s.Old, s.New, s.Bad = Old, New, Bad
s.States = tq.one_of{Old, New, Bad, State("deleted")}
local H = s.States
local t = tq.catalog{schema = H, rows = {
  {ID = "a1", REVISION = 1, VERSION = 1, STAMP = 3, LABEL = "one"},
  {ID = "a2", REVISION = 1, VERSION = 2, PLATFORM = "Web", LABEL = "two"},
  {ID = "a3", REVISION = 1, VERSION = 1, STAMP = 1},
  {ID = "a3", REVISION = 2, VERSION = 2, PLATFORM = "IOS", LABEL = "three"},
  {ID = "a4", REVISION = 1, VERSION = 2, PLATFORM = "Web", LABEL = "four"},
  {ID = "a4", REVISION = 2, VERSION = 1, STAMP = 4},
  {ID = "a5", REVISION = 1, VERSION = 1, STAMP = 2, LABEL = "five"},
  {ID = "a5", REVISION = 2},
  {ID = "a6", REVISION = 1, VERSION = 2, PLATFORM = "Web", LABEL = "six"},
  {ID = "a6", REVISION = 2, VERSION = -2, PLATFORM = "?"},
  {ID = "a7", REVISION = 1, VERSION = 1, STAMP = 9, LABEL = "seven"}}}
t.ID = H.key.id.key[1]
t.REVISION = H.revision
t.VERSION = H.version
t.STAMP = H.stamp
t.PLATFORM = H.platform
t.LABEL = H.label
dwh.STATES = t
s.Account = H:known()

-- A side is an ordinary dimension whose owner is a shop, a bank or nobody:
-- sides 1 and 4 name a shop, side 2 a bank with the same number, side 3
-- nobody. Only side 4 has a large amount.
s.Shop = tq.dimension{key = tq.Integer}
s.Bank = tq.dimension{key = tq.Integer}
s.Side = tq.dimension{key = tq.Integer}
s.Shop:declare("city", tq.String)
s.Bank:declare("code", tq.String)
local shops = tq.catalog{schema = s.Shop, rows = {{ID = 10, CITY = "Oslo"}, {ID = 11, CITY = "Rome"}}}
shops.ID = s.Shop.id.key[1]
shops.CITY = s.Shop.city
dwh.SHOPS = shops
local banks = tq.catalog{schema = s.Bank, rows = {{ID = 10, CODE = "NB"}}}
banks.ID = s.Bank.id.key[1]
banks.CODE = s.Bank.code
dwh.BANKS = banks
local Side = s.Side
Side:declare("kind", tq.String)
Side:declare("number", tq.Integer | nil)
Side:declare("amount", tq.Integer | nil)
local sides = tq.catalog{schema = Side, rows = {
  {ID = 1, KIND = "shop", NUMBER = 10, AMOUNT = 5},
  {ID = 2, KIND = "bank", NUMBER = 10, AMOUNT = 7},
  {ID = 3, KIND = "none"},
  {ID = 4, KIND = "shop", NUMBER = 11, AMOUNT = 50}}}
sides.ID = Side.id.key[1]
sides.KIND = Side.kind
sides.NUMBER = Side.number
sides.AMOUNT = Side.amount
dwh.SIDES = sides
Side.owner = Side:case{
  {Side.kind:eq("shop"), s.Shop.id.key[1]:inverse(Side.number)},
  {Side.kind:eq("bank"), s.Bank.id.key[1]:inverse(Side.number)}}
