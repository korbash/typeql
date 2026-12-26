
local fixture = tq.use('sql_fixtures')
local query = fixture.queries('sample')
local schema = tq.namespace('sql.sample.schema')
tq.use(schema)
tq.set_default_namespace(tq.file_namespace('group_keys'))
schema.Site = tq.dimension{key = tq.String}
schema.Sensor = tq.dimension{key = tq.String}
schema.Reading = tq.dimension{key = tq.Number}
schema.Empty = tq.dimension{key = tq.String}
schema.Flags = tq.dimension{key = tq.Number}

local Site = schema.Site:with_namespace(schema)
Site.identifier = Site.id.key[1]
Site:declare('region', tq.String)
local tables = 'sql.sample.tables'
local sites = fixture.table(schema.Site, Site, tables, 'Sites', {table='sites'},
  {{'site_key', 'id'}, {'region'}})
Site:require_storage{from = {sites}}

local Sensor = schema.Sensor:with_namespace(schema)
Sensor.identifier = Sensor.id.key[1]
Sensor:declare('site', schema.Site | nil)
Sensor:declare('label', tq.String | nil)
Sensor:declare('stored_score', tq.Number | nil)
local offset = tq.Number:parameter('score_offset','Offset for the stored sensor score')
-- The stored score is shifted by a parameter; with_inverse accepts literals
-- only (logs/T3c/bugs.md T3c-5), so the shift is a formula over the stored
-- property. A reference is stored as the id of its site.
Sensor.score = Sensor.stored_score + offset
local sensors = fixture.table(schema.Sensor, Sensor, tables, 'Sensors', {table='sensors'}, {
  {'sensor_key', 'id'}, {'site', Sensor.site:with_namespace(schema).id.key[1]}, {'label'},
  {'score', 'stored_score'},
  {'ingestion', tq.unused},
})
Sensor:require_storage{from = {sensors}}

local Reading = schema.Reading:with_namespace(schema)
Reading.row_key = Reading.id.key[1]
Reading:declare('identifier', tq.Number)
Reading:declare('sensor', schema.Sensor | nil)
Reading:declare('value', tq.Number)
Reading:declare('timestamp', tq.Time)
Reading:require_storage{from = {fixture.table(schema.Reading, Reading, tables, 'Readings', {table='readings'}, {
  {'row_key', Reading.id.key[1]}, {'id', 'identifier'}, {'sensor', Reading.sensor:with_namespace(schema).id.key[1]}, {'value'}, {'at', 'timestamp'},
})}}

local Empty = schema.Empty:with_namespace(schema)
Empty.identifier = Empty.id.key[1]
Empty:require_storage{from = {fixture.rows(schema.Empty, Empty, tables, 'Empty', {}, {{'id'}})}}
local Flags = schema.Flags:with_namespace(schema)
Flags.identifier = Flags.id.key[1]
Flags:declare('enabled', tq.Bool | nil)
Flags:require_storage{from = {fixture.rows(schema.Flags, Flags, tables, 'Flags',
  {{id=1,enabled=false},{id=2,enabled=true},{id=3}}, {{'id'}, {'enabled'}})}}

local measures = tq.namespace('sql.sample.measures')
tq.use(measures)
local measured = Sensor:with_namespace(measures)
measured.total_value = Reading.value:sum{by=Reading.sensor}
measured.mean_value = Reading.value:avg{by=Reading.sensor}
local sensor = Reading.sensor
local site = sensor.site
query('join', Reading, {identifier=Reading.identifier, sensor=sensor.id.key[1], label=sensor.label, region=site.region, value=Reading.value})
query('same_table', Sensor, {identifier=Sensor.id.key[1], label=Sensor.label})
query('reverse_parameter', Reading, {identifier=Reading.identifier, score=sensor.score})
query('pullback', Reading, {identifier=Reading.identifier, sensor=sensor.id.key[1], total_value=sensor.total_value,
  relative_value=Reading.value/sensor.mean_value})

local shared = Reading:filter(Reading.value:gte(10))
query('shared_union', tq.Unit, {value=(shared | shared):count()})
query('count', tq.Unit, {value=Reading:count()})
query('empty', tq.Unit, {value=Empty:count()})
query('flags', Flags, {enabled=Flags.enabled})
query('parameter', tq.Unit, {value=Reading:filter(Reading.value:gte(tq.Number:parameter('minimum','Minimum reading value'))):count()})
query('sensors', tq.Unit, {value=Reading:filter(sensor.id.key[1]:is(tq.String:parameter('sensors','Selected sensors'))):count()})

local day = Reading.timestamp:to_day()
local key = sensor.id.key[1]:coalesce('')
local total = Reading.value:sum{by=tq.tuple{day=day,sensor=key}}
query('previous_calendar_day', Reading, {
  identifier=Reading.identifier, previous=total:at(tq.tuple{day=day-tq.days(1),sensor=key}),
})

local report = tq.use('fixture_grouped_report').build
local site_rows = report(Reading, nil,
  function(input) return {site=input.sensor.site.id.key[1]} end,
  {'site'}, {{},{'site'}},
  {value=function(input,key) return input.value:sum{by=key} end})
local subtotal = site_rows
query('cube', site_rows, {site=subtotal.site, level=subtotal.level, value=subtotal.value}, true)
