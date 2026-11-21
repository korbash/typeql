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
      {selector=namespace .. '.queries.events', view=namespace .. '.output', expected=expected},
      {selector=namespace .. '.queries.count', view=namespace .. '.count', expected={{value=#expected}}},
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
local actor_tag = 'base:81a84465636c6172656482a96e616d657370616365bb73716c2e6e6f6d696e616c5f6964656e746974792e736368656d61a46e616d65'
local user_key = '["' .. actor_tag .. 'a455736572","shared"]'
local bot_key = '["' .. actor_tag .. 'a3426f74","shared"]'
local function actor_cube_row(buyer, seller, level, total)
  return {
    buyer=buyer and 'shared' or null, seller=seller and 'shared' or null,
    buyer_kind=buyer == bot_key and 'interactive' or null,
    seller_kind=seller == bot_key and 'interactive' or null,
    level=level,total=total,
    __typeql_axis_1=buyer or null, __typeql_axis_2=seller or null,
    __typeql_grouping_1=buyer and 0 or 1, __typeql_grouping_2=seller and 0 or 1,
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
          actor_cube_row(user_key,user_key,'["buyer","seller"]',1),
          actor_cube_row(bot_key,bot_key,'["buyer","seller"]',1),
          actor_cube_row(user_key,nil,'["buyer"]',1), actor_cube_row(bot_key,nil,'["buyer"]',1),
          actor_cube_row(nil,user_key,'["seller"]',1), actor_cube_row(nil,bot_key,'["seller"]',1),
          actor_cube_row(nil,nil,'[]',2),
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
  },
}
