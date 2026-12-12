
local seed = tq.use("probe_rows").seed()
local s = tq.namespace('s')
tq.use(s)
tq.set_default_namespace(s)
local dwh = tq.namespace('dwh')
s.User = tq.dimension(); s.Bot = tq.dimension(); s.Deal = tq.dimension()
local User, Bot, Deal = s.User, s.Bot, s.Deal
User:declare('id', tq.Integer, {inverse=true}); User:declare('name', tq.String); User:declare('country', tq.String | nil)
Bot:declare('id', tq.String, {inverse=true}); Bot:declare('name', tq.String); Bot:declare('power', tq.Number)
Deal:declare('id', tq.Integer, {inverse=true}); Deal:declare('buyer', User | Bot | nil); Deal:declare('amount', tq.Number); Deal:declare('at', tq.Time)
local u = tq.catalog{schema = User, rows = seed.USERS_AND_BOTS}; u.ID = u.id; u.NAME = u.name; u.COUNTRY = u.country; dwh.USERS = u
local b = tq.catalog{schema = Bot, rows = seed.BOTS}; b.ID = b.id; b.NAME = b.name; b.POWER = b.power; dwh.BOTS = b
User:require_storage{from = {dwh.USERS}}; Bot:require_storage{from = {dwh.BOTS}}
s.Buyer = tq.one_of{User, Bot}
local Buyer = s.Buyer
local t = tq.catalog{schema = Deal, rows = seed.DEALS_BY_ACTOR}
t.ID = t.id
Buyer.key = Buyer:case{{Buyer:is(User), User.id}, {Buyer:is(Bot), Bot.id}}
t.BUYER_ID = t.buyer.key
t.KIND = Deal:case{{t.buyer:is(User), 'u'}, {t.buyer:is(Bot), 'b'}}
t.AMOUNT = t.amount; t.AT = t.at
dwh.DEALS = t
Deal:require_storage{from = {dwh.DEALS}}
local v = Deal:with_namespace(tq.file_namespace('o'))
local e = Deal:case{{Deal.buyer:is(User), Deal.buyer.name}, default = 'bot'}
e = Deal:case{{Deal.buyer:is(Bot), e:upper()}, {Deal.amount:gt(2), e:lower()}, default = e}
e = Deal:case{{Deal.buyer:is(Bot), e:upper()}, {Deal.amount:gt(3), e:lower()}, default = e}
e = Deal:case{{Deal.buyer:is(Bot), e:upper()}, {Deal.amount:gt(4), e:lower()}, default = e}
e = Deal:case{{Deal.buyer:is(Bot), e:upper()}, {Deal.amount:gt(5), e:lower()}, default = e}
e = Deal:case{{Deal.buyer:is(Bot), e:upper()}, {Deal.amount:gt(6), e:lower()}, default = e}
v.x = e
return v
