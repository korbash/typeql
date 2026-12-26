-- A profile is a selection of the known keys of a history with a text key:
-- the keys whose latest state is registered. A priced stock is a selection
-- of the known keys of a history with a named composite key. A platform
-- side is an ordinary dimension with a text key; equal texts of a profile
-- and a side are two facts.
local s = tq.namespace("known_selection")
local dwh = tq.namespace("known_selection_storage")
tq.use(s)
tq.set_default_namespace(s)

local UserState = tq.history{id = tq.String, revision = tq.Integer}
local Profile = UserState(1)
Profile:declare("registered", tq.Bool)
s.UserStates = tq.one_of{Profile, UserState("deleted")}
local H = s.UserStates
-- u2 never registered, u3 is deleted, u4 registered in its second revision
-- and u5 lost the registration in its second one.
local t = tq.catalog{schema = H, rows = {
  {ID = "u1", REVISION = 1, VERSION = 1, REGISTERED = true},
  {ID = "u2", REVISION = 1, VERSION = 1, REGISTERED = false},
  {ID = "u3", REVISION = 1, VERSION = 1, REGISTERED = true},
  {ID = "u3", REVISION = 2},
  {ID = "u4", REVISION = 1, VERSION = 1, REGISTERED = false},
  {ID = "u4", REVISION = 2, VERSION = 1, REGISTERED = true},
  {ID = "u5", REVISION = 1, VERSION = 1, REGISTERED = true},
  {ID = "u5", REVISION = 2, VERSION = 1, REGISTERED = false},
  {ID = "swap", REVISION = 1, VERSION = 1, REGISTERED = true}}}
t.ID = H.key.id.key[1]
t.REVISION = H.revision
t.VERSION = H.version
t.REGISTERED = H.registered
dwh.USER_STATES = t
s.UserKey = H:known()
local K = s.UserKey
K.registered = K.latest.registered:coalesce(false)
s.User = K:filter(K.registered)

local StockState = tq.history{id = tq.product{shop = tq.String, sku = tq.Integer}, revision = tq.Integer}
local Live = StockState(1)
Live:declare("price", tq.Integer)
s.StockStates = tq.one_of{Live, StockState("deleted")}
local S = s.StockStates
-- The stock (east, 2) is deleted and (west, 1) became priced in its second
-- revision; (east, 1) is cheap.
local st = tq.catalog{schema = S, rows = {
  {SHOP = "east", SKU = 1, REVISION = 1, VERSION = 1, PRICE = 10},
  {SHOP = "east", SKU = 2, REVISION = 1, VERSION = 1, PRICE = 50},
  {SHOP = "east", SKU = 2, REVISION = 2},
  {SHOP = "east", SKU = 3, REVISION = 1, VERSION = 1, PRICE = 40},
  {SHOP = "west", SKU = 1, REVISION = 1, VERSION = 1, PRICE = 5},
  {SHOP = "west", SKU = 1, REVISION = 2, VERSION = 1, PRICE = 35}}}
st.SHOP = S.key.id.key.shop
st.SKU = S.key.id.key.sku
st.REVISION = S.revision
st.VERSION = S.version
st.PRICE = S.price
dwh.STOCK_STATES = st
s.StockKey = S:known()
local Q = s.StockKey
Q.price = Q.latest.price
s.Priced = Q:filter(Q.price:gte(20))

s.Side = tq.dimension{key = tq.String}
s.Side:declare("role", tq.String)
local sd = tq.catalog{schema = s.Side, rows = {
  {ID = "swap", ROLE = "exchange"},
  {ID = "sale", ROLE = "shop"}}}
sd.ID = s.Side.id.key[1]
sd.ROLE = s.Side.role
dwh.SIDES = sd

-- An event names its actor by a text code: the side when the code is the
-- code of the exchange, a profile otherwise. It names a stock by its shop
-- and its number.
s.Event = tq.dimension{key = tq.Integer}
local E = s.Event
E:declare("actor_id", tq.String)
E:declare("shop", tq.String)
E:declare("sku", tq.Integer | nil)
local et = tq.catalog{schema = E, rows = {
  {ID = 1, ACTOR_ID = "u1", SHOP = "east", SKU = 1},
  {ID = 2, ACTOR_ID = "swap", SHOP = "east", SKU = 2},
  {ID = 3, ACTOR_ID = "u2", SHOP = "east", SKU = 3},
  {ID = 4, ACTOR_ID = "u3", SHOP = "west", SKU = 1},
  {ID = 5, ACTOR_ID = "u4", SHOP = "west", SKU = 2},
  {ID = 6, ACTOR_ID = "u5", SHOP = "west"},
  {ID = 7, ACTOR_ID = "sale", SHOP = "east", SKU = 3},
  {ID = 8, ACTOR_ID = "u9", SHOP = "north", SKU = 1},
  {ID = 9, ACTOR_ID = "u1", SHOP = "west", SKU = 1}}}
et.ID = E.id.key[1]
et.ACTOR_ID = E.actor_id
et.SHOP = E.shop
et.SKU = E.sku
dwh.EVENTS = et

E.user = s.User.id.key[1]:inverse(E.actor_id)
E.stock = s.Priced.id.key:inverse(tq.tuple{shop = E.shop, sku = E.sku})
E.actor = E:case{
  {E.actor_id:is("swap"), s.Side.id.key[1]:inverse(E.actor_id)},
  default = s.User.id.key[1]:inverse(E.actor_id)}
E.actor_key = E.actor.id.key[1]
