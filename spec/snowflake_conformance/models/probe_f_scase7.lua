
local seed = tq.use("probe_rows").seed()
local s = tq.namespace('s')
tq.use(s)
tq.set_default_namespace(s)
local dwh = tq.namespace('dwh')
s.Region = tq.dimension{key = tq.Integer}; s.Org = tq.dimension{key = tq.Integer}; s.User = tq.dimension{key = tq.Integer}; s.Order = tq.dimension{key = tq.Integer}
local Region, Org, User, Order = s.Region, s.Org, s.User, s.Order
 Region:declare('name', tq.String)
 Org:declare('region', Region | nil); Org:declare('title', tq.String)
 User:declare('org', Org | nil); User:declare('country', tq.String | nil); User:declare('name', tq.String)
 Order:declare('buyer', User | nil); Order:declare('amount', tq.Number | nil)
Order:declare('qty', tq.Integer); Order:declare('at', tq.Time); Order:declare('status', tq.String | nil)
local r = tq.catalog{schema = Region, rows = seed.REGIONS}; r.ID = r.id.key[1]; r.NAME = r.name; dwh.REGIONS = r
local o = tq.catalog{schema = Org, rows = seed.ORGANIZATIONS}; o.ID = o.id.key[1]; o.REGION_ID = o.region.id.key[1]; o.TITLE = o.title; dwh.ORGS = o
local u = tq.catalog{schema = User, rows = seed.USERS_BY_ORGANIZATION}; u.ID = u.id.key[1]; u.ORG_ID = u.org.id.key[1]; u.COUNTRY = u.country; u.NAME = u.name; dwh.USERS = u
local t = tq.catalog{schema = Order, rows = seed.ORDERS}; t.ID = t.id.key[1]; t.BUYER_ID = t.buyer.id.key[1]; t.AMOUNT = t.amount; t.QTY = t.qty; t.AT = t.at; t.STATUS = t.status; dwh.ORDERS = t
Region:require_storage{from = {dwh.REGIONS}}; Org:require_storage{from = {dwh.ORGS}}; User:require_storage{from = {dwh.USERS}}; Order:require_storage{from = {dwh.ORDERS}}
local v = Order:with_namespace(tq.file_namespace('o'))
local e = Order.qty
e = Order:case{{Order.amount:gt(2), e + 1}, {Order.status:eq('paid'), e * 2}, default = e}
e = Order:case{{Order.amount:gt(3), e + 1}, {Order.status:eq('paid'), e * 2}, default = e}
e = Order:case{{Order.amount:gt(4), e + 1}, {Order.status:eq('paid'), e * 2}, default = e}
e = Order:case{{Order.amount:gt(5), e + 1}, {Order.status:eq('paid'), e * 2}, default = e}
e = Order:case{{Order.amount:gt(6), e + 1}, {Order.status:eq('paid'), e * 2}, default = e}
e = Order:case{{Order.amount:gt(7), e + 1}, {Order.status:eq('paid'), e * 2}, default = e}
v.x = e
return v
