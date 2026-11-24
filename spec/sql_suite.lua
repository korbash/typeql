-- SQLite seeds and exact results are independent of the saved model.
local json = require('typeql.json')
local null = json.null
local day = '2026-01-01T00:00:00Z'
local old = {
  {legacy_id='same', recorded_at=day, units=200, note='old', enabled=false},
  {legacy_id='old-only', recorded_at=day, units=0, note='', enabled=false},
  {legacy_id='duplicate', recorded_at=day, units=100},
  {legacy_id='duplicate', recorded_at=day, units=100},
}
local current = {
  {event_uuid='same', created_at=day, units=3, note='current', enabled=true},
  {event_uuid='new-only', created_at=day, units=10},
  {event_uuid='', created_at=day, units=0, note='', enabled=false},
}
local sample = require('spec.sql_fixtures')
local readings = sample.tables[3]
local gap_rows = {}
for i, row in ipairs(readings.rows) do gap_rows[i] = row end
gap_rows[#gap_rows + 1] = {row_key=7, id=6, sensor='s1', value=8, at='2026-01-04T12:00:00Z'}

local function table_seed(name, columns, rows)
  local fields = {}
  for _, name in ipairs(columns) do
    fields[#fields + 1] = {name=name, kind='any'}
  end
  return {database='DEFAULT', name=name, fields=fields, rows=rows}
end

local function event(origin, id, amount, comment, enabled)
  return {
    identity_source=origin, identity_id=id, source=origin, native_id=id, time=day,
    amount=amount, comment=comment, enabled=enabled,
  }
end

local a = event('old', 'same', 2, 'old', false)
local b = event('old', 'old-only', 0, '', false)
local d = event('old', 'duplicate', 1, null, null)
local c = event('current', 'same', 3, 'current', true)
local n = event('current', 'new-only', 10, null, null)
local e = event('current', '', 0, '', false)
local function reverse(mode, expected)
  local namespace = 'sql.reverse_' .. mode
  return {
    normalize_dates=false,
    tables={
      table_seed('OldEvents', {'legacy_id','recorded_at','units','note','enabled'}, old),
      table_seed('CurrentEvents', {'event_uuid','created_at','units','note','enabled'}, current),
    },
    queries={
      {selector=namespace .. '.queries.events', view=namespace .. '.output', expected=expected, shape={}},
      {selector=namespace .. '.queries.count', view=namespace .. '.count', expected={{value=#expected}}, shape={}},
    },
  }
end

local function catalog_queries(group, expected)
  local queries = {}
  for name, rows in pairs(expected) do
    queries[#queries+1] = {selector='sql.' .. group .. '.' .. name, expected=rows}
  end
  table.sort(queries, function(a,b) return a.selector < b.selector end)
  return {tables={},queries=queries}
end

local human = {id='human',kind=null}
local shared = {id='shared',kind=null}
local interactive = {id='shared',kind='interactive'}
local service = {id='service',kind=null}
local bot = {id='bot',kind='worker'}
local robot = {id='robot',kind='worker'}
local historical = {id='historical',kind='worker'}
local user_key, bot_key = 'user', 'bot'
local function actor_cube_row(buyer, seller, level, total)
  return {
    buyer=buyer and 'shared' or 'all', seller=seller and 'shared' or 'all',
    buyer_kind=buyer == bot_key and 'interactive' or null,
    seller_kind=seller == bot_key and 'interactive' or null,
    level=level,total=total,
  }
end

-- Three raw sources (two keyed, one keyless) in one decoded one_of with a date
-- filter. Shapes bound SQL size and VARIANT joins of this query shape.
local function three_sources()
  local function seed(name, columns, rows)
    local fields = {}
    for _, field in ipairs(columns) do fields[#fields + 1] = {name=field, kind='any'} end
    return {database='fixture', name=name, fields=fields, rows=rows}
  end
  local function gift(id, user, robux, price, code, status, created)
    return {gift_id=id, gift_user=user, robux=robux, gift_price=price, code=code,
      gift_status=status, gift_created=created, gift_updated=created}
  end
  local function pass(id, user, months, price, status, created, renewed)
    return {pass_id=id, pass_user=user, months=months, pass_price=price,
      pass_status=status, pass_created=created, renewed=renewed}
  end
  local function withdrawal(reference, user, amount, currency, status, at)
    return {reference=reference, wallet_user=user, withdrawn=amount, currency=currency,
      withdrawal_status=status, withdrawn_at=at}
  end
  local function row(source, id, user, time, amount, status)
    return {identity_source=source, identity_id=id, source=source, native_id=id,
      user=user, time=time, amount=amount, status=status}
  end
  local recent = {
    row('gift', 'g2', null, '2026-01-03T08:00:00Z', 10, null),
    row('gift', 'g3', 'u2', '2026-01-02T00:00:00Z', 20, 'done'),
    row('pass', 'p1', 'u1', '2026-01-04T00:00:00Z', 4.99, 'active'),
    row('withdrawal', 'w1', 'u2', '2026-01-05T00:00:00Z', 50, 'paid'),
    row('withdrawal', 'g2', 'u4', '2026-01-06T00:00:00Z', 7, null),
  }
  -- Keyed reads use their declared key (no row window); only the keyless read
  -- numbers copies. Branches carry distinct tags: UNION ALL without a conflict
  -- window, and `all:is(branch)` tests the tag instead of a semi-join.
  local function shape(max_bytes)
    return {
      max_bytes=max_bytes,
      metrics={variant_joins=3, fact_joins=3, semi_joins=0, windows=1, unions=0, union_alls=2},
      counts={
        ["ARRAY_CONSTRUCT('read:"]=5,
        ['ROW_NUMBER() OVER (PARTITION BY ARRAY_CONSTRUCT(']=1,
        ['COUNT(*) OVER']=0,
        ['_candidates"']=0,
        ['TypeQL one_of: conflicting']=0,
      },
    }
  end
  return {
    normalize_dates=false,
    tables={
      seed('gift_cards', {'gift_id','gift_user','robux','gift_price','code','gift_status','gift_created','gift_updated'}, {
        gift('g1', 'u1', 400, 5, 'A', 'done', '2026-01-01T10:00:00Z'),
        gift('g2', null, 800, 10, 'B', null, '2026-01-03T08:00:00Z'),
        gift('g3', 'u2', 1700, 20, 'C', 'done', '2026-01-02T00:00:00Z'),
      }),
      seed('superpasses', {'pass_id','pass_user','months','pass_price','pass_status','pass_created','renewed','pass_note'}, {
        pass('p1', 'u1', 1, 4.99, 'active', '2026-01-04T00:00:00Z', true),
        pass('p2', 'u3', 3, 12.5, null, '2026-01-01T23:59:59Z', false),
      }),
      seed('withdrawals', {'reference','wallet_user','withdrawn','currency','withdrawal_status','withdrawn_at','wallet','withdrawal_note'}, {
        withdrawal('w1', 'u2', 50, 'USD', 'paid', '2026-01-05T00:00:00Z'),
        withdrawal('w2', null, 0, 'USD', '', '2026-01-01T00:00:00Z'),
        withdrawal('g2', 'u4', 7, 'EUR', null, '2026-01-06T00:00:00Z'),
      }),
    },
    queries={
      {selector='sql.three_sources.queries.recent', view='sql.three_sources.output', expected=recent, shape=shape(11500)},
      {selector='sql.three_sources.queries.count', view='sql.three_sources.count', expected={{value=#recent}}, shape=shape(6500)},
    },
  }
end

return {
  project='spec/sql_models',
  groups={
    sample=sample,
    calendar_gap={
      tables={sample.tables[1],sample.tables[2],{database=readings.database,name=readings.name,fields=readings.fields,rows=gap_rows}},
      queries={{selector='sql.sample.previous_calendar_day',expected={
        {id=1,previous=null},{id=1,previous=null},{id=2,previous=20},{id=3,previous=null},
        {id=4,previous=null},{id=5,previous=null},{id=6,previous=null},
      }}},
    },
    constants=require('spec.constants_sql_fixtures'),
    products=require('spec.product_sql_fixtures'),
    imports=require('spec.import_sql_fixtures'),
    money=require('spec.money_sql_fixtures'),
    decoded_union=require("spec.decoded_union_sql_fixtures")(false),
    decoded_union_empty=require("spec.decoded_union_sql_fixtures")(true),
    nominal_identity={
      tables={},
      queries={
        {selector='sql.nominal_identity.actors',expected={{kind=null},{kind='interactive'}}},
        {selector='sql.nominal_identity.actor_values',expected={
          {id='shared',kind=null},{id='shared',kind='interactive'},
        }},
        {selector='sql.nominal_identity.projected',expected={{id='shared',kind='interactive'}}},
        {selector='sql.nominal_identity.references',expected={
          {id=6,actor='shared',kind=null,comment=null,is_bot=false,has_actor=true},
          {id=7,actor='shared',kind='interactive',comment='Requests',is_bot=true,has_actor=true},
          {id=8,actor=null,kind=null,comment=null,is_bot=false,has_actor=false},
        }},
        {selector='sql.nominal_identity.grouped',expected={
          {id='shared',total=1,kind=null}, {id='shared',total=1,kind='interactive'},
        }},
        {selector='sql.nominal_identity.group_lookup',expected={
          {id=6,total=1},{id=7,total=1},{id=8,total=null},
        }},
        {selector='sql.nominal_identity.alias_group',expected={{id='shared',total=2}}},
        {selector='sql.nominal_identity.actor_cube',expected={
          actor_cube_row(user_key,user_key,'buyer,seller',1),
          actor_cube_row(bot_key,bot_key,'buyer,seller',1),
          actor_cube_row(user_key,nil,'buyer',1), actor_cube_row(bot_key,nil,'buyer',1),
          actor_cube_row(nil,user_key,'seller',1), actor_cube_row(nil,bot_key,'seller',1),
          actor_cube_row(nil,nil,'',2),
        }},
        {selector='sql.nominal_identity.ranked_actors',expected={
          {id=6,actor=null,kind=null},{id=7,actor='shared',kind='interactive'},{id=8,actor=null,kind=null},
        }},
        {selector='sql.nominal_identity.actor_positions',expected={
          {id=6,position=1},{id=7,position=1},{id=8,position=1},
        }},
        {selector='sql.nominal_identity.compare_references',expected={
          {id=1,same=false,different=true,is_user=true},
          {id=2,same=false,different=true,is_user=false},
          {id=3,same=false,different=true,is_user=true},
          {id=4,same=null,different=null,is_user=null},
          {id=5,same=null,different=null,is_user=null},
        }},
        {selector='sql.nominal_identity.lag_references',expected={
          {id=1,previous=null,previous_is_bot=false},
          {id=2,previous='shared',previous_is_bot=false},
          {id=3,previous='shared',previous_is_bot=true},
          {id=4,previous='shared',previous_is_bot=false},
          {id=5,previous=null,previous_is_bot=false},
        }},
        {selector='sql.nominal_identity.uniq_references',expected={{value=2}}},
        {selector='sql.nominal_identity.visitor_counts',expected={
          {id='shared',kind=null,visits=2},{id='shared',kind='interactive',visits=1},
        }},
      },
    },
    normalization=catalog_queries('normalization', {
      kinds={{kind='interactive'},{kind='worker'}},
      kind_details={
        {kind='interactive',name='Interactive',comment='Handles requests'},
        {kind='worker',name='Worker',comment='Runs background jobs'},
      },
      flags={
        {value=false,label='Off',enabled=false,amount=0,note=''},
        {value=true,label='On',enabled=true,amount=1,note=null},
      },
      partial_names={{kind='interactive',name='Interactive'},{kind='worker',name='Worker'},{kind='unknown',name=null}},
      actors={human,shared,bot,interactive},
      nested={human,shared,bot,interactive,service},
      filtered={bot,interactive},
      references={{id=1,kind=null},{id=2,kind='worker'},{id=3,kind=null},{id=4,kind=null}},
      reference_details={
        {id=1,name=null,comment=null},{id=2,name='Worker',comment='Runs background jobs'},
        {id=3,name=null,comment=null},{id=4,name=null,comment=null},
      },
      actor_names={{id='human',name=null},{id='shared',name=null},{id='bot',name='Worker'},{id='shared',name='Interactive'}},
    }),
    finite_actors=catalog_queries('finite_actors', {
      bots={robot,interactive,historical},
      actors={human,shared,robot,interactive,historical},
      nested={human,shared,robot,interactive,historical,service},
      references={
        {id=1,kind=null,comment=null},{id=2,kind='worker',comment='Work'},{id=3,kind=null,comment=null},
        {id=4,kind=null,comment=null},{id=5,kind='worker',comment='Old work'},
        {id=6,kind=null,comment=null},{id=7,kind='interactive',comment='Requests'},
      },
      projected={{kind='worker'},{kind='interactive'},{kind='worker'}},
      reference_flags={
        {id=1,is_bot=false},{id=2,is_bot=true},{id=3,is_bot=null},{id=4,is_bot=false},
        {id=5,is_bot=true},{id=6,is_bot=false},{id=7,is_bot=true},
      },
      bot_flags={{id='robot',is_bot=true},{id='shared',is_bot=true},{id='historical',is_bot=true}},
      other={service,robot,interactive,historical},
    }),
    set_union=require('spec.set_union_sql_fixtures'),
    reverse_sources=reverse('plain', {a,b,d,c,n,e}),
    reverse_sources_filtered=reverse('filtered', {a,d,c,e}),
    reverse_sources_archive=reverse('archive', {b,d,c,n,e}),
    three_sources=three_sources(),
  },
}
