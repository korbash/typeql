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
    set_union=require('spec.set_union_sql_fixtures'),
    reverse_sources=reverse('plain', {a,b,d,c,n,e}),
    reverse_sources_filtered=reverse('filtered', {a,d,c,e}),
    reverse_sources_archive=reverse('archive', {b,d,c,n,e}),
  },
}
