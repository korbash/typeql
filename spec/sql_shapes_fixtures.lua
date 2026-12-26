-- Seeds, exact rows and SQL shapes of spec/sql_models/shapes.lua.
local null = require('typeql.json').null

local function seed(name, columns, rows)
  local fields = {}
  for _, field in ipairs(columns) do fields[#fields + 1] = {name=field, kind='any'} end
  return {database='fixture', name=name, fields=fields, rows=rows}
end

local function reads(counts)
  local out = {}
  for table, count in pairs(counts) do
    if table == 'LEFT JOIN' then
      out['join:left'] = count
    else
      out['table:"fixture"."' .. table .. '"'] = count
    end
  end
  return out
end

local function shape(metrics, structure)
  return {metrics=metrics, structure=structure}
end

return {
  normalize_dates=false,
  tables={
    seed('shape_users', {'user_id', 'country'}, {
      {user_id=1, country='DE'}, {user_id=2, country=null}, {user_id=42, country='FR'},
    }),
    seed('shape_bots', {'bot_id'}, {{bot_id=42}}),
    seed('shape_deals', {'deal_id', 'amount', 'buyer_id', 'qty2', 'note', 'vip_id'}, {
      {deal_id=1, amount=10, buyer_id=1, qty2=4, note='plain', vip_id=1},
      -- A dangling buyer and an odd stored quantity.
      {deal_id=2, amount=5, buyer_id=9, qty2=3, note='a\nb\tc\r\nd', vip_id=2},
      {deal_id=3, amount=5, buyer_id=null, qty2=-6, note=null, vip_id=42},
      {deal_id=4, amount=1, buyer_id=1, qty2=0, note='x', vip_id=null},
      {deal_id=5, amount=7, buyer_id=2, qty2=10, note='a\nb', vip_id=1},
    }),
    seed('shape_orders', {'order_id', 'buyer_kind', 'buyer_id'}, {
      {order_id=1, buyer_kind='user', buyer_id=42},
      {order_id=2, buyer_kind='bot', buyer_id=42},
      {order_id=3, buyer_kind='alien', buyer_id=42},
      {order_id=4, buyer_kind=null, buyer_id=42},
      {order_id=5, buyer_kind='user', buyer_id=null},
      {order_id=6, buyer_kind='user', buyer_id=99},
      {order_id=7, buyer_kind='bot', buyer_id=7},
    }),
    seed('shape_card', {'id', 'amount'}, {{id=1, amount=20}, {id=2, amount=5}}),
    seed('shape_cash', {'id', 'amount'}, {{id=3, amount=16}, {id=4, amount=15}, {id=5, amount=40}}),
  },
  queries={
    -- §3.4: a null or dangling partition reference gives null. Rule 4: a
    -- reference into Vip (country DE) is null for users 2 and 42.
    {selector='sql.shapes.queries.deals', view='sql.shapes.deals', expected={
      {identifier=1, qty=2, rn=2, prev=1, vip=1},
      {identifier=2, qty=null, rn=null, prev=null, vip=null},
      {identifier=3, qty=-3, rn=null, prev=null, vip=null},
      {identifier=4, qty=0, rn=1, prev=null, vip=null},
      {identifier=5, qty=5, rn=1, prev=null, vip=1},
    }, shape=shape({windows=2, fact_joins=0, semi_joins=0},
      reads{shape_deals=1, shape_users=1, ['LEFT JOIN']=2})},
    -- A literal with a newline, a tab and \r\n keeps its bytes.
    {selector='sql.shapes.queries.notes', view='sql.shapes.ids', expected={
      {identifier=1, note='plain'}, {identifier=4, note='x'}, {identifier=5, note='a\nb'},
    }, shape={contains={"<> 'a\nb\tc\r\nd')"}}},
    {selector='sql.shapes.queries.kinds', view='sql.shapes.kinds', expected={
      {identifier='line1\nline2', title='tab\there'},
    }, shape={contains={"'line1\nline2'", "'cr\r\nlf'"}}},
    -- Two aggregates by one key: each table is read once, one GROUP BY by
    -- the stored BUYER_ID is joined once; dangling and null keys match no user.
    {selector='sql.shapes.queries.users', view='sql.shapes.users', expected={
      {identifier=1, n=2, total=11}, {identifier=2, n=1, total=7}, {identifier=42, n=null, total=null},
    }, shape=shape({fact_joins=0}, reads{shape_deals=1, shape_users=1, ['LEFT JOIN']=1})},
    {selector='sql.shapes.queries.orders', view='sql.shapes.orders', expected={
      {identifier=1, is_bot=false, is_user=true, nobuyer=false},
      {identifier=2, is_bot=true, is_user=false, nobuyer=false},
      {identifier=3, is_bot=false, is_user=false, nobuyer=true},
      {identifier=4, is_bot=false, is_user=false, nobuyer=true},
      {identifier=5, is_bot=false, is_user=false, nobuyer=true},
      {identifier=6, is_bot=false, is_user=false, nobuyer=true},
      {identifier=7, is_bot=false, is_user=false, nobuyer=true},
    }, shape=shape({semi_joins=0, fact_joins=0, computed_join_keys=0},
      reads{shape_orders=1, shape_users=1, shape_bots=1, ['LEFT JOIN']=2})},
    -- The CARD part contradicts `kind = 'cash'`: it is not read.
    {selector='sql.shapes.queries.cash_big', view='sql.shapes.purchases', expected={
      {identifier=3, amount=16}, {identifier=5, amount=40},
    }, shape=shape({union_alls=0}, {['table:"fixture"."shape_card"']=0, ['table:"fixture"."shape_cash"']=1, ['LEFT JOIN']=0,
      ['read_predicate:"fixture"."shape_cash":AMOUNT:>']=1})},
    -- Every conjunct of a filter chain reaches each part's read.
    {selector='sql.shapes.queries.range', view='sql.shapes.purchases', expected={
      {identifier=1, amount=20}, {identifier=3, amount=16}, {identifier=4, amount=15},
    }, shape=shape({union_alls=1}, {['rhs:>= 10.0']=2, ['rhs:< 30.0']=2,
      ['read_predicate:"fixture"."shape_card":AMOUNT:>=']=1,
      ['read_predicate:"fixture"."shape_card":AMOUNT:<']=1,
      ['read_predicate:"fixture"."shape_cash":AMOUNT:>=']=1,
      ['read_predicate:"fixture"."shape_cash":AMOUNT:<']=1})},
  },
}
