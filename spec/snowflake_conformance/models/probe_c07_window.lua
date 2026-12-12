
local seed = tq.use("probe_rows").seed()
local s = tq.namespace('s')
tq.use(s)
tq.set_default_namespace(s)
local dwh = tq.namespace('dwh')
s.User = tq.dimension(); s.Deal = tq.dimension()
local User, Deal = s.User, s.Deal
User:declare('id', tq.Integer, {inverse=true})
User:declare('country', tq.String | nil)
User:declare('email', tq.String | nil)
User:declare('score', tq.Number | nil)
local u = tq.catalog{schema = User, rows = seed.USERS_FOR_DEALS}; u.USER_ID = u.id; u.COUNTRY = u.country; dwh.USERS = u
local p = tq.catalog{schema = User, rows = seed.PROFILES}; p.USER_ID = p.id; p.SCORE = p.score; dwh.PROFILES = p
local e = tq.catalog{schema = User:filter(User.email:is_not(nil)), rows = seed.EMAILS}; e.USER_ID = e.id; e.EMAIL = e.email; dwh.EMAILS = e
User:require_storage{from = {dwh.USERS, dwh.PROFILES, dwh.EMAILS}}
Deal:declare('id', tq.Integer, {inverse=true}); Deal:declare('buyer', User); Deal:declare('amount', tq.Number)
local d = tq.catalog{schema = Deal, rows = seed.DEALS_BY_USER}; d.ID = d.id; d.BUYER_ID = d.buyer.id; d.AMOUNT = d.amount; dwh.DEALS = d
Deal:require_storage{from = {dwh.DEALS}}
local v = User:with_namespace(tq.file_namespace('o'))
v.rn = User.id:row_number{order_by = User.score, partition_by = User.country}
v.em = User.email
return v
