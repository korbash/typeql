-- SQLite seeds and exact results are independent of the saved model.
local json = require('typeql.json')
local null = json.null
local day = '2026-01-01T00:00:00Z'
-- Two copies of the event 'duplicate': rows are keyed by their load number.
local old = {
  {load_id=1, legacy_id='same', recorded_at=day, units=200, note='old', enabled=false},
  {load_id=2, legacy_id='old-only', recorded_at=day, units=0, note='', enabled=false},
  {load_id=3, legacy_id='duplicate', recorded_at=day, units=100},
  {load_id=4, legacy_id='duplicate', recorded_at=day, units=100},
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
      table_seed('OldEvents', {'load_id','legacy_id','recorded_at','units','note','enabled'}, old),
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

local human = {identifier='human',kind=null}
local shared = {identifier='shared',kind=null}
local interactive = {identifier='shared',kind='interactive'}
local service = {identifier='service',kind=null}
local bot = {identifier='bot',kind='worker'}
local robot = {identifier='robot',kind='worker'}
local historical = {identifier='historical',kind='worker'}
local user_key = '{"type":{"@base":["sql.nominal_identity.schema","User"]},"key":["shared"]}'
local bot_key = '{"type":{"@base":["sql.nominal_identity.schema","Bot"]},"key":["shared"]}'
local function actor_cube_row(buyer, seller, level, total)
  return {
    buyer=buyer and 'shared' or 'all', seller=seller and 'shared' or 'all',
    buyer_kind=buyer == bot_key and 'interactive' or null,
    seller_kind=seller == bot_key and 'interactive' or null,
    level=level,total=total,
  }
end

-- Three raw sources (two keyed by an injective id, one by an explicit key) in
-- one decoded one_of with a date filter. Shapes bound SQL size and VARIANT
-- joins of this query shape.
local function three_sources()
  local function seed(name, columns, rows)
    local fields = {}
    for _, field in ipairs(columns) do
      local kind = (field=='gift_created' or field=='gift_updated' or field=='pass_created' or field=='withdrawn_at') and 'datetime' or 'any'
      fields[#fields + 1] = {name=field, kind=kind}
    end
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
  -- Branches carry distinct tags, so no two share a fact: every branch
  -- evaluates its values next to its read and the branches are concatenated
  -- with UNION ALL. No read identity is numbered or joined back, and no
  -- branch choice is repeated per column.
  local function shape(max_bytes)
    return {
      max_bytes=max_bytes,
      metrics={variant_joins=0, fact_joins=0, semi_joins=0, windows=0, service_windows=0, unions=0, union_alls=2},
      structure={
        ['function:ARRAY_CONSTRUCT']=0,
        ['window:service']=0,
        ['window:COUNT']=0,
        ['diagnostic:one_of']=0,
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
      {selector='sql.three_sources.queries.recent', view='sql.three_sources.output', expected=recent, shape=shape(5500)},
      {selector='sql.three_sources.queries.count', view='sql.three_sources.count', expected={{value=#recent}}, shape=shape(2500)},
    },
  }
end

-- RobuxPurchase shape: two parts of one withdrawal table with disjoint
-- method row conditions, two other part tables with explicit row keys and a
-- tuple identity. Unused columns are never read. Every branch
-- evaluates its own values next to its read: no read identity, no join back,
-- no branch choice per column, and a preview filter moves into the branches.
local function robux()
  local function seed(name, columns, rows)
    local fields = {}
    for _, field in ipairs(columns) do
      local kind = (field=='w_created' or field=='pass_created' or field=='gift_created') and 'datetime' or 'any'
      fields[#fields + 1] = {name=field, kind=kind}
    end
    return {database='fixture', name=name, fields=fields, rows=rows}
  end
  local function withdrawal(id, method, user, amount, status, created)
    return {withdrawal_id=id, method_id=method, w_user=user, w_amount=amount,
      w_status=status, w_created=created, w_note='n', w_wallet=null}
  end
  local function purchase(source, id, user, time, total, status)
    return {identity_source=source, identity_id=id, user=user, time=time, total=total, status=status}
  end
  local all = {
    purchase('gamepass', 'w1', 'u1', '2026-01-03T00:00:00Z', 10, 'ok'),
    purchase('gamepass', 'w2', null, '2026-01-01T00:00:00Z', 20, null),
    purchase('fastpass', 'w3', 'u2', '2026-01-04T00:00:00Z', 5, 'paid'),
    purchase('fastpass', 'w1', 'u3', '2026-01-06T00:00:00Z', 7, null),
    purchase('superpass', 'p1', 'u1', '2026-01-02T00:00:00Z', 4.99, 'active'),
    purchase('superpass', 'p2', 'u3', '2026-01-01T00:00:00Z', 12.5, null),
    purchase('giftcard', 'g1', 'u1', '2026-01-02T10:00:00Z', 6, 'done'),
    purchase('giftcard', 'g2', null, '2025-12-31T00:00:00Z', 1, null),
  }
  local recent, gamepass, range = {}, {}, {}
  for _, row in ipairs(all) do
    if row.time >= '2026-01-02' then recent[#recent + 1] = row end
    if row.time >= '2026-01-02' and row.time < '2026-01-05' then range[#range + 1] = row end
    if row.identity_source == 'gamepass' then gamepass[#gamepass + 1] = row end
  end
  local function ranked(source, id, rank, user_rank, status_rank, share)
    return {identity_source=source, identity_id=id, rank=rank, user_rank=user_rank,
      status_rank=status_rank, share=share}
  end
  -- Ranks count every purchase although only recent ones are shown.
  local ranks = {
    ranked('gamepass', 'w1', 6, 3, 3, null),
    ranked('fastpass', 'w3', 3, 1, 4, 5 / -5),
    ranked('fastpass', 'w1', 5, 1, 6, 7 / -3),
    ranked('superpass', 'p1', 2, 1, 1, 4.99 / -5.01),
    ranked('giftcard', 'g1', 4, 2, 2, 6 / -4),
  }
  local filter = "rhs:>= TO_TIMESTAMP_TZ('2026-01-02T00:00:00Z')"
  local function shape(max_bytes, filters)
    return {
      max_bytes=max_bytes,
      metrics={variant_joins=0, fact_joins=0, semi_joins=0, windows=0, service_windows=0, unions=0, union_alls=3},
      structure={
        ['function:ARRAY_CONSTRUCT']=0,
        ['window:COUNT']=0,
        ['column:W_NOTE']=0, ['column:W_WALLET']=0, ['column:MONTHS']=0, ['column:CODE']=0,
        ['diagnostic:one_of']=0,
        [filter]=filters,
      },
    }
  end
  return {
    normalize_dates=false,
    tables={
      seed('back_withdrawals', {'withdrawal_id','method_id','w_user','w_amount','w_status','w_created','w_note','w_wallet'}, {
        withdrawal('w1', 1, 'u1', 10, 'ok', '2026-01-03T00:00:00Z'),
        withdrawal('w2', 2, null, 20, null, '2026-01-01T00:00:00Z'),
        withdrawal('w3', 5, 'u2', 5, 'paid', '2026-01-04T00:00:00Z'),
        withdrawal('w1', 5, 'u3', 7, null, '2026-01-06T00:00:00Z'),
        withdrawal('w4', 3, 'u1', 99, 'ok', '2026-01-05T00:00:00Z'),
        withdrawal('w9', null, 'u1', 98, 'ok', '2026-01-05T00:00:00Z'),
      }),
      seed('superpasses', {'pass_id','pass_user','pass_price','pass_status','pass_created','months'}, {
        {pass_id='p1', pass_user='u1', pass_price=4.99, pass_status='active', pass_created='2026-01-02T00:00:00Z', months=1},
        {pass_id='p2', pass_user='u3', pass_price=12.5, pass_status=null, pass_created='2026-01-01T00:00:00Z', months=3},
      }),
      seed('gift_cards', {'gift_id','gift_user','gift_price','gift_status','gift_created','code'}, {
        {gift_id='g1', gift_user='u1', gift_price=6, gift_status='done', gift_created='2026-01-02T10:00:00Z', code='A'},
        {gift_id='g2', gift_user=null, gift_price=1, gift_status=null, gift_created='2025-12-31T00:00:00Z', code='B'},
      }),
    },
    queries={
      {selector='sql.robux.queries.recent', view='sql.robux.output', expected=recent, shape=(function()
        local recent_shape=shape(6000, 3)
        recent_shape.structure['read_predicate:"fixture"."back_withdrawals":W_CREATED:>=']=1
        recent_shape.structure['read_predicate:"fixture"."gift_cards":GIFT_CREATED:>=']=1
        recent_shape.structure['read_predicate:"fixture"."superpasses":PASS_CREATED:>=']=1
        return recent_shape
      end)()},
      -- Parts whose source literal contradicts the filter are not read; the
      -- two withdrawal parts share one read of their table.
      {selector='sql.robux.queries.gamepass', view='sql.robux.output', expected=gamepass, shape={
        metrics={reads=1, joins=0, variant_joins=0, fact_joins=0, union_alls=0},
        structure={['table:"fixture"."back_withdrawals"']=1, ['table:"fixture"."superpasses"']=0,
          ['table:"fixture"."gift_cards"']=0, ['column:_fact_key']=0, ["rhs:= 'gamepass'"]=0},
      }},
      -- Every conjunct of a filter chain reaches each part's rows.
      {selector='sql.robux.queries.range', view='sql.robux.output', expected=range, shape={
        metrics={reads=3, joins=0, variant_joins=0, fact_joins=0, union_alls=3},
        structure={['table:"fixture"."back_withdrawals"']=1, ['table:"fixture"."superpasses"']=1,
          ['table:"fixture"."gift_cards"']=1, ['column:_fact_key']=0,
          [filter]=3, ["rhs:< TO_TIMESTAMP_TZ('2026-01-05T00:00:00Z')"]=3},
      }},
      {selector='sql.robux.queries.count', view='sql.robux.count', expected={{value=#all}}, shape=shape(4000, 0)},
      -- Windows rank the whole population in their own stages; the filter
      -- only moves into the branches of the displayed rows.
      {selector='sql.robux.queries.recent', view='sql.robux.ranked', expected=ranks, shape={
        metrics={variant_joins=0, windows=3, service_windows=0, unions=0},
        structure={['ordering:asc_nulls_last']=4,
          ['table:"fixture"."back_withdrawals"']=1,
          ['table:"fixture"."gift_cards"']=1,
          ['table:"fixture"."superpasses"']=1},
        column_types={rank={nullable=false}, user_rank={nullable=true}},
      }},
      -- A filter on a window is not moved below it: per branch the window
      -- would rank only that branch.
      {selector='sql.robux.queries.top3', view='sql.robux.output', expected={all[8], all[5], all[3]},
        shape={metrics={windows=1}, structure={['rhs:<= 3']=4}}},
    },
  }
end

-- Inverse by a tuple key with a null component, and a keyed read row whose
-- declared key is null: that row is not a fact of the decoder population.
local function inverse_keys()
  local function seed(name, columns, rows)
    local fields = {}
    for _, field in ipairs(columns) do fields[#fields + 1] = {name=field, kind='any'} end
    return {database='fixture', name=name, fields=fields, rows=rows}
  end
  return {
    normalize_dates=false,
    tables={
      seed('key_parties', {'pid', 'plabel'}, {{pid='p1', plabel='One'}, {pid=null, plabel='Nobody'}}),
      seed('key_archive', {'aid', 'alabel'}, {{aid='a1', alabel='Arch'}, {aid='a2', alabel=null}}),
      seed('key_orders', {'oid', 'osrc', 'fk'}, {
        {oid='o1', osrc='p', fk='p1'}, {oid='o2', osrc='a', fk='a1'}, {oid='o3', osrc='p', fk=null},
        {oid='o4', osrc='p', fk='zz'}, {oid='o5', osrc='a', fk=null},
      }),
    },
    queries={
      {selector='sql.inverse_keys.queries.orders', view='sql.inverse_keys.orders', expected={
        {identifier='o1', label='One', nid='p1'}, {identifier='o2', label='Arch', nid='a1'},
        {identifier='o3', label=null, nid=null}, {identifier='o4', label=null, nid=null}, {identifier='o5', label=null, nid=null},
      }},
      {selector='sql.inverse_keys.queries.parties', view='sql.inverse_keys.parties', expected={
        {src='p', nid='p1', label='One'}, {src='a', nid='a1', label='Arch'}, {src='a', nid='a2', label=null},
      }},
    },
  }
end

local function image_projection_inverse()
  local events = table_seed('image_projection_events',
    {'id', 'project_id', 'token', 'requested_project', 'requested_token'}, {
      {id=1, project_id='first', token='x', requested_project='first', requested_token='y'},
      {id=2, project_id='first', token='y', requested_project='second', requested_token=null},
      {id=3, project_id='second', token=null, requested_project='missing', requested_token='x'},
      {id=4, project_id=null, token=null, requested_project=null, requested_token=null},
    })
  events.database = 'fixture'
  return {
    normalize_dates=false,
    tables={events},
    queries={{
      selector='sql.image_projection_inverse.Event', view='sql.image_projection_inverse.output',
      expected={
        {identifier=1, exists=true, project='first', token='y', has_token=true, reversed_project='first', extended_exists=true},
        {identifier=2, exists=true, project='second', token=null, has_token=false, reversed_project='second', extended_exists=false},
        {identifier=3, exists=false, project=null, token=null, has_token=null, reversed_project=null, extended_exists=false},
        {identifier=4, exists=true, project=null, token=null, has_token=false, reversed_project=null, extended_exists=true},
      },
    }},
  }
end

-- Row keys (semantics §5.4): DEALS keyed by DEAL_ID, a dangling BUYER_ID gives
-- a null buyer, a null scalar key row is not a fact, the unused RAW_FLAG is
-- never read, DAILY is read by its (DAY, COUNTRY) projections (its JP row has
-- no deals: the image comes from the table), and an explicit tuple key with a
-- null component keeps its rows. No service window numbers rows.
local function row_keys()
  local function seed(name, columns, rows)
    local fields = {}
    for _, field in ipairs(columns) do
      local kind = (field=='created_at') and 'datetime' or 'any'
      fields[#fields + 1] = {name=field, kind=kind}
    end
    return {database='fixture', name=name, fields=fields, rows=rows}
  end
  local function shape(max_bytes)
    return {
      max_bytes=max_bytes,
      metrics={service_windows=0, windows=0},
      structure={['function:ROW_NUMBER']=0, ['column:RAW_FLAG']=0, ['function:ARRAY_CONSTRUCT']=0},
    }
  end
  return {
    normalize_dates=false,
    tables={
      seed('row_users', {'user_id', 'user_name'}, {
        {user_id='u1', user_name='Ann'}, {user_id='u2', user_name='Bob'},
      }),
      seed('row_deals', {'deal_id', 'amount', 'buyer_id', 'country', 'created_at', 'raw_flag'}, {
        {deal_id=1, amount=10, buyer_id='u1', country='DE', created_at='2026-01-01T10:00:00Z', raw_flag='x'},
        {deal_id=2, amount=20, buyer_id='zz', country='DE', created_at='2026-01-01T12:00:00Z', raw_flag='y'},
        {deal_id=3, amount=5, buyer_id=null, country='FR', created_at='2026-01-02T00:00:00Z', raw_flag=null},
        {deal_id=null, amount=99, buyer_id='u2', country='FR', created_at='2026-01-02T00:00:00Z', raw_flag='z'},
      }),
      seed('row_daily', {'day', 'country', 'revenue'}, {
        {day='2026-01-01', country='DE', revenue=30},
        {day='2026-01-02', country='FR', revenue=5},
        {day='2026-01-03', country='JP', revenue=7},
      }),
      seed('row_events', {'entry_key', 'source', 'native_id', 'units'}, {
        {entry_key=1, source='a', native_id='x', units=1}, {entry_key=2, source='a', native_id=null, units=2},
        {entry_key=3, source='b', native_id=null, units=3},
      }),
    },
    queries={
      {selector='sql.row_keys.queries.deals', view='sql.row_keys.deals', expected={
        {identifier=1, amount=10, buyer='Ann'}, {identifier=2, amount=20, buyer=null}, {identifier=3, amount=5, buyer=null},
      }, shape=shape(4000)},
      {selector='sql.row_keys.queries.daily', view='sql.row_keys.daily', expected={
        {day='2026-01-01', country='DE', revenue=30}, {day='2026-01-02', country='FR', revenue=5},
        {day='2026-01-03', country='JP', revenue=7},
      }, shape=shape(4000)},
      {selector='sql.row_keys.queries.entries', view='sql.row_keys.entries', expected={
        {source='a', native_id='x', units=1}, {source='a', native_id=null, units=2},
        {source='b', native_id=null, units=3},
      }, shape=shape(4000)},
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
        {identifier=1,previous=null},{identifier=1,previous=null},{identifier=2,previous=20},{identifier=3,previous=null},
        {identifier=4,previous=null},{identifier=5,previous=null},{identifier=6,previous=null},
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
          {identifier='shared',kind=null},{identifier='shared',kind='interactive'},
        }},
        {selector='sql.nominal_identity.projected',expected={{identifier='shared',kind='interactive'}}},
        {selector='sql.nominal_identity.references',expected={
          {identifier=6,actor=user_key,kind=null,comment=null,is_bot=false,has_actor=true},
          {identifier=7,actor=bot_key,kind='interactive',comment='Requests',is_bot=true,has_actor=true},
          {identifier=8,actor=null,kind=null,comment=null,is_bot=false,has_actor=false},
        }},
        {selector='sql.nominal_identity.grouped',expected={
          {identifier=user_key,total=1,kind=null}, {identifier=bot_key,total=1,kind='interactive'},
        }},
        {selector='sql.nominal_identity.group_lookup',expected={
          {identifier=6,total=1},{identifier=7,total=1},{identifier=8,total=null},
        }},
        {selector='sql.nominal_identity.alias_group',expected={{identifier=user_key,total=2}}},
        {selector='sql.nominal_identity.actor_cube',expected={
          actor_cube_row(user_key,user_key,'buyer,seller',1),
          actor_cube_row(bot_key,bot_key,'buyer,seller',1),
          actor_cube_row(user_key,nil,'buyer',1), actor_cube_row(bot_key,nil,'buyer',1),
          actor_cube_row(nil,user_key,'seller',1), actor_cube_row(nil,bot_key,'seller',1),
          actor_cube_row(nil,nil,'',2),
        }, shape={
          metrics={array_values=0,type_checks=0},
          excludes={"'product:", "'tuple roles ", "'base:", "'read:"},
          structure={['function:ARRAY_CONSTRUCT']=0,['function:TO_VARIANT']=0},
        }},
        {selector='sql.nominal_identity.ranked_actors',expected={
          {identifier=6,actor=null,kind=null},{identifier=7,actor=bot_key,kind='interactive'},{identifier=8,actor=null,kind=null},
        }},
        -- Deal 8 has no actor: a null partition key gives a null position.
        {selector='sql.nominal_identity.actor_positions',expected={
          {identifier=6,position=1},{identifier=7,position=1},{identifier=8,position=null},
        }},
        {selector='sql.nominal_identity.compare_references',expected={
          {identifier=1,same=false,different=true,is_user=true},
          {identifier=2,same=false,different=true,is_user=false},
          {identifier=3,same=false,different=true,is_user=true},
          {identifier=4,same=null,different=null,is_user=null},
          {identifier=5,same=null,different=null,is_user=null},
        }},
        {selector='sql.nominal_identity.lag_references',expected={
          {identifier=1,previous=null,previous_is_bot=false},
          {identifier=2,previous=user_key,previous_is_bot=false},
          {identifier=3,previous=bot_key,previous_is_bot=true},
          {identifier=4,previous=user_key,previous_is_bot=false},
          {identifier=5,previous=null,previous_is_bot=false},
        }},
        {selector='sql.nominal_identity.uniq_references',expected={{value=2}}},
        {selector='sql.nominal_identity.visitor_counts',expected={
          {identifier=user_key,kind=null,visits=2},{identifier=bot_key,kind='interactive',visits=1},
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
      references={{identifier=1,kind=null},{identifier=2,kind='worker'},{identifier=3,kind=null},{identifier=4,kind=null}},
      reference_details={
        {identifier=1,name=null,comment=null},{identifier=2,name='Worker',comment='Runs background jobs'},
        {identifier=3,name=null,comment=null},{identifier=4,name=null,comment=null},
      },
      actor_names={{identifier='human',name=null},{identifier='shared',name=null},{identifier='bot',name='Worker'},{identifier='shared',name='Interactive'}},
    }),
    finite_actors=catalog_queries('finite_actors', {
      bots={robot,interactive,historical},
      actors={human,shared,robot,interactive,historical},
      nested={human,shared,robot,interactive,historical,service},
      references={
        {identifier=1,kind=null,comment=null},{identifier=2,kind='worker',comment='Work'},{identifier=3,kind=null,comment=null},
        {identifier=4,kind=null,comment=null},{identifier=5,kind='worker',comment='Old work'},
        {identifier=6,kind=null,comment=null},{identifier=7,kind='interactive',comment='Requests'},
      },
      projected={{kind='worker'},{kind='interactive'},{kind='worker'}},
      reference_flags={
        {identifier=1,is_bot=false},{identifier=2,is_bot=true},{identifier=3,is_bot=null},{identifier=4,is_bot=false},
        {identifier=5,is_bot=true},{identifier=6,is_bot=false},{identifier=7,is_bot=true},
      },
      bot_flags={{identifier='robot',is_bot=true},{identifier='shared',is_bot=true},{identifier='historical',is_bot=true}},
      other={service,robot,interactive,historical},
    }),
    set_union=require('spec.set_union_sql_fixtures'),
    reverse_sources=reverse('plain', {a,b,d,c,n,e}),
    reverse_sources_filtered=reverse('filtered', {a,d,c,e}),
    reverse_sources_archive=reverse('archive', {b,d,c,n,e}),
    three_sources=three_sources(),
    robux=robux(),
    inverse_keys=inverse_keys(),
    image_projection_inverse=image_projection_inverse(),
    row_keys=row_keys(),
    shapes=require('spec.sql_shapes_fixtures'),
  },
}
