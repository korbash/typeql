local tq = require("typeql")
local json = require("typeql.json")

-- Shared by the dependency-free compiler tests and the optional SQL-engine
-- execution checks. Duplicate reading rows are intentional (SQL bag semantics).
return function()
  local project = tq.project { name = "sql-fixtures" }
  local Site = project:dimension {
    name = "Site", identity = tq.String,
    metrics = { region = tq.returns(tq.String) },
  }
  local Sensor = project:dimension {
    name = "Sensor", identity = tq.String,
    metrics = {
      site = tq.returns(Site, { nullable = true }),
      label = tq.returns(tq.String, { nullable = true }),
    },
  }
  local Reading = project:derive {
    name = "Reading",
    metrics = {
      id = tq.returns(tq.Number),
      sensor = tq.returns(Sensor, { nullable = true }),
      value = tq.returns(tq.Number),
      at = tq.returns(tq.Time),
    },
  }
  local tables = {
    sites = project:derive {
      name = "StoredSites", metrics = { site_key = Site.id, region = Site.region },
    }:materialized_as { database = "fixture", table = "sites" },
    sensors = project:derive {
      name = "StoredSensors",
      metrics = {
        sensor_key = Sensor.id, site = Sensor.site, label = Sensor.label,
        ingestion = tq.undefined(tq.String),
      },
    }:materialized_as { database = "fixture", table = "sensors" },
    readings = project:derive {
      name = "StoredReadings",
      metrics = { id = Reading.id, sensor = Reading.sensor, value = Reading.value, at = Reading.at },
    }:materialized_as { database = "fixture", table = "readings" },
  }
  Site:from(tables.sites)
  Sensor:from(tables.sensors)
  Reading:from(tables.readings)
  local total_value=project:metric(Sensor,'total_value',tq.Number,function(sensor)
    return Reading.value:sum{by=Reading.sensor}:at(sensor)
  end)
  local mean_value=project:metric(Sensor,'mean_value',tq.Number|tq.Null,function(sensor)
    return Reading.value:avg{by=Reading.sensor}:at(sensor)
  end)
  local Empty=project:catalog{name='Empty',metrics={id=tq.returns(tq.String)},rows={}}
  local Flags=project:catalog{name='Flags',metrics={enabled=tq.returns(tq.Bool|tq.Null)},rows={{enabled=false},{enabled=true},{}}}


  local queries = {}
  queries.join = tq.result("Nested reference joins", tq.fields {
    { "id", Reading.id }, { "sensor", Reading.sensor },
    { "label", Reading.sensor.label }, { "region", Reading.sensor.site.region },
    { "value", Reading.value },
  })
  queries.same_table = tq.result("Local identity navigation", tq.fields {
    { "id", Sensor.id }, { "label", Sensor.id.label },
  })
  queries.pullback = tq.result("Aggregate pullback", tq.fields {
    { "id", Reading.id }, { "sensor", Reading.sensor },
    { "total_value", Reading.sensor.total_value },
    { "relative_value", Reading.value / Reading.sensor.mean_value },
  })
  local shared = Reading:filter(Reading.value:gte(10)):select { "id" }
  queries.shared_union = tq.one_of { shared, shared }:count()
  queries.count = Reading:count()
  queries.empty = Empty:count()
  queries.flags = Flags
  queries.union = tq.one_of {
    Reading:select { "sensor", "value" }, Reading:select { "sensor" },
  }
  local site = Reading.sensor.site:cube()
  local site_value=Reading.value:sum{by=site}
  queries.cube = tq.result("Site subtotals", tq.fields {
    { "site", site_value._1 }, { "value", site_value },
  })
  local per_sensor = Reading:count { by = tq.pair(site, Reading.sensor) }
  local sensors=per_sensor:count{by=per_sensor._1}
  local repeats=per_sensor:gte(2):sum{by=per_sensor._1}
  queries.nested_cube = tq.result("Sensors at each subtotal", tq.fields {
    { "site", sensors._1 }, { "sensors", sensors },
    { "repeat_sensors", repeats },
  })
  local day = Reading.at:to_day()
  local value = Reading.value:sum { by = day }
  queries.window = tq.result("Daily shift", tq.fields {
    { "day", value._1 }, { "value", value },
    { "previous", value:lag { order_by = value._1 } },
  })
  local by_site = Reading.value:sum { by = tq.pair(day, site) }
  queries.window_cube = tq.result("Shift at each cube level", tq.fields {
    { "day", by_site._1 }, { "site", by_site._2 }, { "value", by_site },
    { "previous", by_site:lag { partition_by = by_site._2, order_by = by_site._1 } },
  })
  local ranked = Reading:assign {
    previous = Reading.at:lag { partition_by = Reading.sensor, order_by = Reading.at },
  }
  queries.window_filter = ranked:filter(ranked.previous:is_not_null()):count()
  local calendar_day=Reading.at:to_string('YYYY-MM-DD'):to_date()
  local daily_total=Reading.value:sum{by=tq.tuple{day=calendar_day,sensor=Reading.sensor}}
  queries.previous_calendar_day=tq.result('Previous calendar day for the same sensor',{
    {'id',Reading.id},
    {'previous',daily_total:at(tq.tuple{day=calendar_day-tq.days(1),sensor=Reading.sensor})},
  })
  local numbered = Reading:assign {
    position = Reading.id:row_number { partition_by = Reading.sensor, order_by = { Reading.at, Reading.id } },
  }
  queries.row_number = numbered:select { "id", "position" }
  queries.row_number_filtered = numbered:filter(numbered.id:eq(2)):select { "position" }
  local minimum = Reading.value:parameter("minimum", "Minimum reading value")
  queries.parameter = Reading:filter(Reading.value:gte(minimum)):count()
  local sensors = Reading.sensor:parameter("sensors", "Selected sensors")
  queries.set_parameter = Reading:filter(Reading.sensor:isin(sensors)):count()
  local top = Reading.sensor:top { by = Reading.value, limit = 1, other = "Other" }
  local top_value=Reading.value:sum{by=top}
  queries.top = tq.result("Top sensor", tq.fields {
    { "sensor", top_value._1 }, { "value", top_value },
  })
  local top_cube = top:cube()
  local top_total=Reading.value:sum{by=top_cube}
  queries.top_cube = tq.result("Top sensor with grand total", tq.fields {
    { "sensor", top_total._1 }, { "value", top_total },
  })
  local null = json.null
  return {
    project = project, tables = tables, queries = queries,
    bindings = {minimum=10,sensors={"s1","s2"}},
    Sensor = Sensor, Reading = Reading,
    rows = {
      sites = {
        { site_key = "north", region = "A" }, { site_key = "south", region = "B" },
      },
      sensors = {
        { sensor_key = "s1", site = "north", label = "Sensor one" },
        { sensor_key = "s2", site = "south", label = "Sensor two" },
        { sensor_key = "s3" },
      },
      readings = {
        { id = 1, sensor = "s1", value = 10, at = "2026-01-01T12:00:00Z" },
        { id = 1, sensor = "s1", value = 10, at = "2026-01-01T12:00:00Z" },
        { id = 2, sensor = "s1", value = 20, at = "2026-01-02T12:00:00Z" },
        { id = 3, sensor = "s2", value = 7, at = "2026-01-01T12:00:00Z" },
        { id = 4, sensor = "s3", value = 3, at = "2026-01-01T12:00:00Z" },
        { id = 5, value = 5, at = "2026-01-01T12:00:00Z" },
      },
    },
    expected = {
      union = {
        {"s1",10},{"s1",10},{"s1",20},{"s2",7},{"s3",3},{null,5},
        {"s1",null},{"s1",null},{"s1",null},{"s2",null},{"s3",null},{null,null},
      },
      count = { { 6 } }, shared_union = { { 6 } }, empty = { { 0 } },
      flags = { { false }, { true }, { null } },
      parameter = { { 3 } }, window_filter = { { 2 } },
      previous_calendar_day={{1,null},{1,null},{2,20},{3,null},{4,null},{5,null}},
      row_number = {{1,1},{1,2},{2,3},{3,1},{4,1},{5,1}},
      row_number_filtered = {{3}},
      set_parameter = { { 4 } },
      same_table = { { "s1", "Sensor one" }, { "s2", "Sensor two" }, { "s3", null } },
      join = {
        { 1, "s1", "Sensor one", "A", 10 },
        { 1, "s1", "Sensor one", "A", 10 },
        { 2, "s1", "Sensor one", "A", 20 },
        { 3, "s2", "Sensor two", "B", 7 },
        { 4, "s3", null, null, 3 }, { 5, null, null, null, 5 },
      },
      pullback = {
        { 1, "s1", 40, 0.75 }, { 1, "s1", 40, 0.75 }, { 2, "s1", 40, 1.5 },
        { 3, "s2", 7, 1 }, { 4, "s3", 3, 1 }, { 5, null, null, null },
      },
      cube = { { "north", 40, 0 }, { "south", 7, 0 }, { null, 47, 1 } },
      nested_cube = { { "north", 1, 1, 0 }, { "south", 1, 0, 0 }, { null, 2, 1, 1 } },
      top = { { "s1", 40 }, { "Other", 15 } },
      top_cube = { { "s1", 40, 0 }, { "Other", 15, 0 }, { null, 55, 1 } },
      window = { { "2026-01-01", 35, null }, { "2026-01-02", 20, 35 } },
      window_cube = {
        { "2026-01-01", "north", 20, null, 0 }, { "2026-01-02", "north", 20, 20, 0 },
        { "2026-01-01", "south", 7, null, 0 },
        { "2026-01-01", null, 27, null, 1 }, { "2026-01-02", null, 20, 27, 1 },
      },
    },
  }
end
