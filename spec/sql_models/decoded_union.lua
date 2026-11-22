local tq = require('typeql')
local fixture = require('support')
local registry = tq.namespace('sql.decoded_union')
local function query(name, dimension, fields, prepared)
  local namespace = tq.namespace('sql.decoded_union.' .. name)
  if prepared then
    registry:with_fields_in(tq.file_namespace('projected'))[name] = dimension
  else
    registry[name] = dimension
  end
  local out = registry[name]:with_namespace(namespace)
  for field, expr in pairs(fields) do out[field] = expr end
end
local schema = tq.namespace('sql.decoded_union.schema')
tq.set_default_namespace(tq.file_namespace('prepared'))

local function actor(name)
  schema[name] = tq.dimension()
  local dimension = schema[name]
  local view = dimension:with_namespace(schema)
  view:declare('id', tq.Integer, {inverse=true})
  local source = tq.catalog{schema=view, rows={{id=42}}}
  fixture.bind(view, {source=source, namespace='sql.decoded_union.' .. name}, function(out,raw)
    out.id = raw.id
  end)
  return dimension, view, source
end
local User, user, people = actor('User')
local Bot, bot, bots = actor('Bot')
schema.Order = tq.dimension()
local Order = schema.Order:with_namespace(schema)
Order:declare('id', tq.Integer, {inverse=true})
Order:declare('buyer', User | Bot | nil)
Order:declare('year', tq.Integer)
Order:declare('stamp', tq.Time | nil)
Order:declare('email', tq.String)
Order:declare('amount', tq.Number)
schema.RawOrder = tq.dimension()
local raw_order = schema.RawOrder:with_namespace(schema)
raw_order:declare('id', tq.Integer)
raw_order:declare('base', tq.String)
raw_order:declare('actor_id', tq.Integer)
raw_order:declare('year', tq.Integer)
raw_order:declare('stamp', tq.Time | nil)
raw_order:declare('email', tq.String)
raw_order:declare('amount', tq.Number)
local orders = raw_order:materialized_as{database='fixture',table='decoder_orders'}
local decoded = tq.file_namespace('decoded')
Order:from({orders=orders, people=people, bots=bots}, function(read)
  local raw = read.orders:with_namespace(orders.columns)
  local out = read.orders:with_namespace(decoded)
  out.id = raw.id
  out.year = raw.year
  out.stamp = raw.stamp
  out.email = raw.email
  out.amount = raw.amount
  out.buyer = read.orders:case{
    {raw.base:eq('user'), user.id:inverse(raw.actor_id)},
    {raw.base:eq('bot'), bot.id:inverse(raw.actor_id)},
  }
  return read.orders:with_namespace(decoded)
end, {identity='id'})

local Buyers = Order.buyer:image{'buyer'}
query('buyers', Buyers, {label=Buyers.buyer}, true)
query('counts', registry.buyers, {orders=Order:count{by=Order.buyer}})
query('unique', tq.Unit, {buyers=Order.buyer:uniq()})
query('ordered', Order, {
  id=Order.id,
  buyer=Order.buyer,
  is_bot=Order.buyer:is(Bot),
  position=Order.id:row_number{partition_by=Order.buyer, order_by=Order.id},
})
query('nullable_day', Order, {day=Order.stamp:to_day()})
local Emails = Order.email:image{'address'}
local Amounts = Order.amount:image{'amount'}
local mixed = tq.one_of{Emails, Amounts}
query('mixed', mixed, {label=mixed:case{{Emails, Emails.address}, {Amounts, Amounts.amount}}})

local report = require('spec.grouped_report')
local cube = report(Order, schema, function(input) return {year=input.year} end,
  {'year'}, {{},{'year'}},
  {orders=function(input,key) return input:count{by=key} end})
query('year_cube', cube, {year=cube.year, orders=cube.orders}, true)

local grid = tq.product{order=Order, marker=tq.Unit}
local partial_grid = tq.product{order=Order:filter(Order.id:lte(2)), marker=tq.Unit}
local grids = tq.one_of{grid,partial_grid}
query('products', tq.Unit, {products=grids:count()})
local distinct_roles = tq.one_of{grid, tq.product{other=Order, marker=tq.Unit}}
query('product_roles', tq.Unit, {products=distinct_roles:count()})
