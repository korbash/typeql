local tq = require('typeql')
local fixture = require('support')
local query = fixture.queries('sample')
local schema = tq.namespace('sql.sample.schema')
tq.use(schema)
tq.set_default_namespace(tq.file_namespace('group_keys'))
schema.Site = tq.dimension(tq.String)
schema.Sensor = tq.dimension(tq.String)
schema.Reading = tq.dimension(tq.Number)
schema.Empty = tq.dimension(tq.String)
schema.Flags = tq.dimension(tq.Number)

local Site = schema.Site.with_namespace(schema)
Site:declare('id', tq.String, {inverse=true})
Site:declare('region', tq.String)
local sites = fixture.storage(Site, 'sql.sample.sites', 'sites', {site_key=Site.id, region=Site.region})
fixture.bind(Site, sites, function(out, raw)
  out.id = raw.site_key
  out.region = raw.region
end)

local Sensor = schema.Sensor.with_namespace(schema)
Sensor:declare('id', tq.String, {inverse=true})
Sensor:declare('site', schema.Site | nil)
Sensor:declare('label', tq.String | nil)
Sensor:declare('score', tq.Number | nil)
local offset = tq.Number:parameter('score_offset','Offset for the stored sensor score')
local sensors = fixture.storage(Sensor, 'sql.sample.sensors', 'sensors', {
  sensor_key=Sensor.id, site=Sensor.site, label=Sensor.label, score=Sensor.score-offset, ingestion='',
})
fixture.bind(Sensor, sensors, function(out, raw)
  out.id = raw.sensor_key
  out.site = raw.site
  out.label = raw.label
  out.score = raw.score + offset
end)

local Reading = schema.Reading.with_namespace(schema)
Reading:declare('row_key', tq.Number, {inverse=true})
Reading:declare('id', tq.Number)
Reading:declare('sensor', schema.Sensor | nil)
Reading:declare('value', tq.Number)
Reading:declare('timestamp', tq.Time)
local readings = fixture.storage(Reading, 'sql.sample.readings', 'readings', {
  row_key=Reading.row_key, id=Reading.id, sensor=Reading.sensor, value=Reading.value, at=Reading.timestamp,
})
fixture.bind(Reading, readings, function(out, raw)
  out.row_key = raw.row_key
  out.id = raw.id
  out.sensor = raw.sensor
  out.value = raw.value
  out.timestamp = raw.at
end, 'row_key')

local Empty = schema.Empty.with_namespace(schema)
Empty:declare('id', tq.String, {inverse=true})
local empty_source = tq.catalog{schema=Empty, rows={}}
fixture.bind(Empty, {source=empty_source, namespace='sql.sample.empty_input'}, function(out, raw)
  out.id = raw.id
end)
local Flags = schema.Flags.with_namespace(schema)
Flags:declare('id', tq.Number, {inverse=true})
Flags:declare('enabled', tq.Bool | nil)
local flag_source = tq.catalog{schema=Flags, rows={{id=1,enabled=false},{id=2,enabled=true},{id=3}}}
fixture.bind(Flags, {source=flag_source, namespace='sql.sample.flags_input'}, function(out, raw)
  out.id = raw.id
  out.enabled = raw.enabled
end)

local measures = tq.namespace('sql.sample.measures')
tq.use(measures)
local measured = Sensor.with_namespace(measures)
measured.total_value = Reading.value:sum{by={sensor=Reading.sensor}}
measured.mean_value = Reading.value:avg{by={sensor=Reading.sensor}}
local sensor = Reading.sensor
local site = sensor.site
query('join', Reading, {id=Reading.id, sensor=sensor, label=sensor.label, region=site.region, value=Reading.value})
query('same_table', Sensor, {id=Sensor.id, label=Sensor.label})
query('reverse_parameter', Reading, {id=Reading.id, score=sensor.score})
query('pullback', Reading, {id=Reading.id, sensor=sensor, total_value=sensor.total_value,
  relative_value=Reading.value/sensor.mean_value})

local shared = Reading:filter(Reading.value:gte(10))
query('shared_union', tq.Unit, {value=tq.one_of{shared,shared}:count()})
query('count', tq.Unit, {value=Reading:count()})
query('empty', tq.Unit, {value=Empty:count()})
query('flags', Flags, {enabled=Flags.enabled})
query('parameter', tq.Unit, {value=Reading:filter(Reading.value:gte(tq.Number:parameter('minimum','Minimum reading value'))):count()})
query('sensors', tq.Unit, {value=Reading:filter(sensor.id:is(tq.String:parameter('sensors','Selected sensors'))):count()})

local day = Reading.timestamp:to_day()
local key = sensor.id:coalesce('')
local total = Reading.value:sum{by={period=tq.tuple{day=day,sensor=key}}}
query('previous_calendar_day', Reading, {
  id=Reading.id, previous=total:at(tq.tuple{day=day-tq.days(1),sensor=key}),
})

local by_site = {site=site.id:cube()}
local site_view = tq.namespace('sql.sample.by_site')
local site_rows = tq.cube{namespace=site_view,by=by_site,metrics={value=Reading.value:sum{by=by_site}}}
local subtotal = site_rows.with_namespace(site_view)
query('cube', site_rows, {site=subtotal.site, level=subtotal.level, value=subtotal.value})
