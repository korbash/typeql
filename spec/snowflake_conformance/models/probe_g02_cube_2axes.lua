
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
local obs = Order:filter(Order.status:is_not(nil))
local function lvl(st, day, name)
  local k = tq.tuple{level = name, status = st, day = day}
  local img = k:image()
  img.n = obs:count{by = k}
  img.total = obs.amount:sum{by = k}
  return img
end
local a = lvl(obs.status, obs.at:to_day(), 'sd')
local b = lvl(obs.status, tq.unit, 's')
local c = lvl(tq.unit, obs.at:to_day(), 'd')
local rows = tq.one_of{a, b, c}
for _, f in ipairs{'status', 'day', 'level', 'n', 'total'} do
  rows[f] = rows:case{{rows:is(a), a[f]}, {rows:is(b), b[f]}, {rows:is(c), c[f]}}
end
return rows
