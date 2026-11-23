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

local function actor(name, rows)
  schema[name] = tq.dimension()
  local dimension = schema[name]
  local view = dimension:with_namespace(schema)
  view:declare('id', tq.Integer, {inverse=true})
  local source = tq.catalog{schema=view, rows=rows or {{id=42}}}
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
Order:declare('booked', tq.Day | nil)
Order:declare('fixed', tq.Number)
schema.RawOrder = tq.dimension()
local raw_order = schema.RawOrder:with_namespace(schema)
raw_order:declare('id', tq.Integer)
raw_order:declare('base', tq.String)
raw_order:declare('actor_id', tq.Integer)
raw_order:declare('year', tq.Integer)
raw_order:declare('stamp', tq.Time | nil)
raw_order:declare('email', tq.String)
raw_order:declare('amount', tq.Number)
raw_order:declare('booked', tq.Day | nil)
raw_order:declare('fixed', tq.Number)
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
  out.booked = raw.booked
  out.fixed = raw.fixed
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
local day_or_email = Order:case{{Order.id:eq(1), Order.booked}, default=Order.email}
query('mixed_day_union', Order, {label=day_or_email})
schema.Order._value = Order:case{{Order.id:eq(1), Order.booked}, default='n/a'}
query('mixed_day_display', Order, {label=Order.id:inverse(Order.id)})
query('fixed_decimal_text', Order, {
  plain=Order:case{{Order.id:eq(0), tq.unit}, default=Order.fixed},
  mixed=Order:case{{Order.id:eq(0), 'n/a'}, default=Order.fixed},
})
local Emails = Order.email:image{'address'}
local Amounts = Order.amount:image{'amount'}
local mixed = tq.one_of{Emails, Amounts}
query('mixed', mixed, {label=mixed:case{{mixed:is(Emails), Emails.address}, {mixed:is(Amounts), Amounts.amount}}})
local mixed_facts = tq.one_of{Amounts, User}
query('mixed_fact_union', tq.Unit, {facts=mixed_facts:count()})
local mixed_key = Order:case{{Order.id:eq(1), Order.buyer}, default=Order.amount}
query('mixed_fact_case', tq.Unit, {facts=mixed_key:uniq()})
local mixed_number = Order:case{{Order.id:eq(1), tq.unit}, default=Order.amount}
local mixed_ratio = Order:case{{Order.id:eq(1), 'summary'}, default=Order.amount / 2}
local mixed_tenth = Order:case{{Order.id:eq(1), 0.1}, default='other'}
query('canonical_amount', Order, {amount=mixed_number})
query('canonical_ratio', Order, {ratio=mixed_ratio, tenth=mixed_tenth})

local report = require('spec.grouped_report')
local axis_reads = 0
local cube = report(Order, schema, function(input)
  axis_reads = axis_reads + 1
  if axis_reads > 2 then error('the grand total must not request axis metrics') end
  return {year=input.year}
end,
  {'year'}, {{},{'year'}},
  {orders=function(input,key) return input:count{by=key} end})
query('year_cube', cube, {year=cube.year, orders=cube.orders}, true)
query('year_cube_axes', registry.year_cube, {year=cube.year})

local rolled = Order:case{{Order.id:eq(1), tq.unit}, default=Order.buyer}
query('unit_equality', Order, {id=Order.id, rolled=rolled:eq(tq.unit)})

local Badge, badge = actor('Badge', {{id=1},{id=2},{id=3}})
Badge._value = badge:case{{badge.id:eq(1), 'primary'}, {badge.id:eq(2), 1.5}}
local badge_ref = badge.id:inverse(badge.id)
query('mixed_display', Badge, {
  label=badge:case{{badge.id:eq(3), 2.5}, default=badge_ref},
  plain=badge_ref,
})

local grid = tq.product{order=Order, marker=tq.Unit}
local partial_grid = tq.product{order=Order:filter(Order.id:lte(2)), marker=tq.Unit}
local grids = tq.one_of{grid,partial_grid}
query('products', tq.Unit, {products=grids:count()})
local distinct_roles = tq.one_of{grid, tq.product{other=Order, marker=tq.Unit}}
query('product_roles', tq.Unit, {products=distinct_roles:count()})
