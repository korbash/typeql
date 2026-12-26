-- Users are the known keys of a history with a text key, and a profile is a
-- selection of them. A platform side is an ordinary dimension with a text
-- key, an item is a known key of another history with a numeric key, and a
-- place has a composite key. Equal texts of a user and a side are two facts.
local s = tq.namespace("union_known")
local dwh = tq.namespace("union_known_storage")
tq.use(s)
tq.set_default_namespace(s)

local UserState = tq.history{id = tq.String, revision = tq.Integer}
local Profile = UserState(1)
Profile:declare("name", tq.String)
Profile:declare("registered", tq.Bool)
s.UserStates = tq.one_of{Profile, UserState("deleted")}
local H = s.UserStates
-- User u3 is deleted and u2 never registered.
local t = tq.catalog{schema = H, rows = {
  {ID = "u1", REVISION = 1, VERSION = 1, NAME = "ann", REGISTERED = true},
  {ID = "u2", REVISION = 1, VERSION = 1, NAME = "bob", REGISTERED = false},
  {ID = "u3", REVISION = 1, VERSION = 1, NAME = "cat", REGISTERED = true},
  {ID = "u3", REVISION = 2},
  {ID = "swap", REVISION = 1, VERSION = 1, NAME = "dan", REGISTERED = true}}}
t.ID = H.key.id.key[1]
t.REVISION = H.revision
t.VERSION = H.version
t.NAME = H.name
t.REGISTERED = H.registered
dwh.USER_STATES = t
s.UserKey = H:known()
local K = s.UserKey
K.registered = K.latest.registered:coalesce(false)
s.User = K:filter(K.registered)

local ItemState = tq.history{id = tq.Integer, revision = tq.Integer}
local Listed = ItemState(1)
Listed:declare("title", tq.String)
s.ItemStates = tq.one_of{Listed, ItemState("deleted")}
local I = s.ItemStates
local it = tq.catalog{schema = I, rows = {
  {ID = 7, REVISION = 1, VERSION = 1, TITLE = "cap"},
  {ID = 8, REVISION = 1, VERSION = 1, TITLE = "hat"},
  {ID = 8, REVISION = 2}}}
it.ID = I.key.id.key[1]
it.REVISION = I.revision
it.VERSION = I.version
it.TITLE = I.title
dwh.ITEM_STATES = it
s.ItemKey = I:known()

s.Side = tq.dimension{key = tq.String}
s.Side:declare("role", tq.String)
local st = tq.catalog{schema = s.Side, rows = {
  {ID = "swap", ROLE = "exchange"},
  {ID = "sale", ROLE = "shop"}}}
st.ID = s.Side.id.key[1]
st.ROLE = s.Side.role
dwh.SIDES = st

s.Place = tq.dimension{key = tq.product{shop = tq.String, shelf = tq.Integer}}
s.Place:declare("label", tq.String)
local pt = tq.catalog{schema = s.Place, rows = {
  {SHOP = "east", SHELF = 1, LABEL = "door"},
  {SHOP = "u1", SHELF = 2, LABEL = "wall"}}}
pt.SHOP = s.Place.id.key.shop
pt.SHELF = s.Place.id.key.shelf
pt.LABEL = s.Place.label
dwh.PLACES = pt

s.Actor = tq.one_of{s.User, s.Side}

-- An event names its actor by a text code with a kind beside it. Event 4
-- names an unknown user, 5 a deleted one, 3 one that never registered, and
-- 6 names the user whose key equals the key of a side.
s.Event = tq.dimension{key = tq.Integer}
local E = s.Event
E:declare("kind", tq.String)
E:declare("code", tq.String)
E:declare("number", tq.Integer | nil)
E:declare("owner", s.UserKey | nil)
E:declare("member", s.User | nil)
local et = tq.catalog{schema = E, rows = {
  {ID = 1, KIND = "user", CODE = "u1", NUMBER = 7, OWNER = "u2", MEMBER = "u1"},
  {ID = 2, KIND = "side", CODE = "swap", OWNER = "u9"},
  {ID = 3, KIND = "user", CODE = "u2", NUMBER = 8},
  {ID = 4, KIND = "user", CODE = "u9", NUMBER = 9, OWNER = "u1"},
  {ID = 5, KIND = "user", CODE = "u3"},
  {ID = 6, KIND = "user", CODE = "swap", NUMBER = 2, OWNER = "u3", MEMBER = "swap"},
  {ID = 7, KIND = "place", CODE = "u1", NUMBER = 2},
  {ID = 8, KIND = "item", CODE = "", NUMBER = 8},
  {ID = 9, KIND = "none", CODE = ""}}}
et.ID = E.id.key[1]
et.KIND = E.kind
et.CODE = E.code
et.NUMBER = E.number
et.OWNER = E.owner.id.key[1]
et.MEMBER = E.member.id.key[1]
dwh.EVENTS = et

local user = s.User.id.key[1]:inverse(E.code)
local side = s.Side.id.key[1]:inverse(E.code)
local place = s.Place.id.key:inverse(tq.tuple{shop = E.code, shelf = E.number})
-- A profile or a side, found by the code.
E.actor = E:case{{E.kind:eq("side"), side}, {E.kind:eq("user"), user}}
-- A known user, registered or not, or a side.
E.party = E:case{
  {E.kind:eq("side"), side},
  {E.kind:eq("user"), s.UserKey.id.key[1]:inverse(E.code)}}
-- The stored profile, or else the side of the code.
E.host = E.member:is_not():choose(E.member, side)
-- A known user, registered or not, or a known item.
E.subject = E:case{
  {E.kind:eq("user"), s.UserKey.id.key[1]:inverse(E.code)},
  {E.kind:eq("item"), s.ItemKey.id.key[1]:inverse(E.number)}}
-- A profile or a place.
E.where = E:case{{E.kind:eq("place"), place}, {E.kind:eq("user"), user}}
