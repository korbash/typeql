
local seed = tq.use("probe_rows").seed()
local deals = tq.namespace('deals')
tq.use(deals)
deals.User = tq.dimension()
deals.Deal = tq.dimension()
local user = deals.User:with_namespace(deals)
user:declare('id', tq.Integer, {inverse=true})
user:declare('country', tq.String | nil)
local deal = deals.Deal:with_namespace(deals)
deal:declare('id', tq.Integer, {inverse=true})
deal:declare('amount', tq.Number)
deal:declare('buyer', deals.User | nil)
local dwh = tq.namespace('dwh')
local u = tq.catalog{schema = deals.User, rows = seed.USERS_WITH_PROFILES}
u.USER_ID = u.id
u.COUNTRY = u.country
dwh.USERS = u
local t = tq.catalog{schema = deals.Deal, rows = seed.DEALS_WITH_DANGLING_BUYER}
t.DEAL_ID = t.id
t.AMOUNT = t.amount
t.BUYER_ID = t.buyer.id
t.RAW_FLAG = tq.unused
dwh.DEALS = t
deals.Deal:require_storage{from = {dwh.DEALS}}
deals.User:require_storage{from = {dwh.USERS}}
return deals.Deal
