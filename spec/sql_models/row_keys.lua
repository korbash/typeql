-- Row keys inferred from stored expressions (semantics §5.4), in the table
-- form of docs/reverse-sources.md: DEALS is keyed by DEAL_ID, the stored
-- injective Deal.id; BUYER_ID stores User.id(Deal.buyer) and is decoded
-- through User.id⁻¹ using the published table of User (USERS); DAILY over the published
-- (day, country) image is keyed by its stored projections. ENTRIES has an
-- explicit composite key with a null component. SQL identifies a read row only
-- by its key columns: no ROW_NUMBER() over all columns, unused columns unread.

local schema = tq.namespace('sql.row_keys.schema')
schema.User = tq.dimension()
schema.Deal = tq.dimension()
local user = schema.User:with_namespace(schema)
user:declare('id', tq.String, {inverse=true})
user:declare('name', tq.String)
local deal = schema.Deal:with_namespace(schema)
deal:declare('id', tq.Integer, {inverse=true})
deal:declare('amount', tq.Number)
deal:declare('buyer', schema.User | nil)
deal:declare('country', tq.String)
deal:declare('created_at', tq.Time)
schema.Entry = tq.dimension()
local entry = schema.Entry:with_namespace(schema)
entry:declare('id', tq.product{source=tq.String, native_id=tq.String | nil}, {inverse=true})
entry:declare('units', tq.Number)
tq.use(schema)

local dwh = tq.namespace('sql.row_keys.dwh')
-- USERS: key USER_ID, the stored injective User.id.
local u = schema.User:materialized_as{database='fixture', table='row_users'}
u.USER_ID = u.id
u.USER_NAME = u.name
dwh.USERS = u

-- DEALS: key DEAL_ID; BUYER_ID stores User.id(Deal.buyer); RAW_FLAG is never read.
local t = schema.Deal:materialized_as{database='fixture', table='row_deals'}
t.DEAL_ID = t.id
t.AMOUNT = t.amount
t.BUYER_ID = t.buyer.id
t.COUNTRY = t.country
t.CREATED_AT = t.created_at
t.RAW_FLAG = tq.unused
dwh.DEALS = t

schema.User:require_storage{from = {dwh.USERS}}
schema.Deal:require_storage{from = {dwh.DEALS}}

-- Daily revenue by (day, country): the key is the stored projections of the
-- grouping key, without an artificial id.
local reports = tq.namespace('sql.row_keys.reports')
local day_key = tq.tuple{day=schema.Deal.created_at:to_day(), country=schema.Deal.country}
local Days = day_key:image()
Days.revenue = schema.Deal.amount:sum{by=day_key}
reports:with_fields_in(reports).DailyRevenue = Days
tq.use(reports)
local d = reports.DailyRevenue:materialized_as{database='fixture', table='row_daily'}
d.DAY = d.day
d.COUNTRY = d.country
d.REVENUE = d.revenue
dwh.DAILY = d
reports.DailyRevenue:require_storage{from = {dwh.DAILY}}

-- Entries: the trusted explicit key is the tuple (SOURCE, NATIVE_ID) whose
-- NATIVE_ID may be null.
local e = schema.Entry:materialized_as{
  database='fixture', table='row_events', key={'SOURCE', 'NATIVE_ID'},
}
e.SOURCE = e.id.source
e.NATIVE_ID = e.id.native_id
e.UNITS = e.units
dwh.ENTRIES = e
schema.Entry:require_storage{from = {dwh.ENTRIES}}

local queries = tq.namespace('sql.row_keys.queries')
queries.deals = schema.Deal
local deal_view = schema.Deal:with_namespace(tq.namespace('sql.row_keys.deals'))
deal_view.id = deal.id
deal_view.amount = deal.amount
deal_view.buyer = deal.buyer.name
queries.daily = reports.DailyRevenue
local daily_view = reports.DailyRevenue:with_namespace(tq.namespace('sql.row_keys.daily'))
daily_view.day = reports.DailyRevenue.day
daily_view.country = reports.DailyRevenue.country
daily_view.revenue = reports.DailyRevenue.revenue
queries.entries = schema.Entry
local entry_view = schema.Entry:with_namespace(tq.namespace('sql.row_keys.entries'))
entry_view.source = entry.id.source
entry_view.native_id = entry.id.native_id
entry_view.units = entry.units
