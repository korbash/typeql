local expect=require('spec.support')
local tq=require('typeql')
local S=require('typeql.dimensions.set')
tq.use('OwnedTemporalScalar')
tq.use('OwnedTemporalConversions')

local function fixture()
  local p=tq.project()
  local Event=p:dimension('Event',tq.Integer)
  local id=p:metric(Event,'id',tq.Integer,{inverse=true})
  local at=p:metric(Event,'at',tq.Time)
  local maybe=p:metric(Event,'maybe',tq.Time | nil)
  local duration=p:metric(Event,'duration',tq.Hours)
  return p,Event,{id,at,maybe,duration}
end

describe('Built-in dimensions and temporal precision',function()
  it.skip('constructs durations without semantic barriers and reuses their syntax across projects',"step 5: transient native definition is unavailable through saved facade restoration; restore owned Cell/Name DTO projection",function()
    local native=require('typeql.native')
    local before=native.transport_totals().construction_barriers
    local duration=native.construction_scope(function() return tq.hours(1) end)
    expect.equal(native.transport_totals().construction_barriers,before)
    for i=1,2 do
      local p=tq.project()
      local Event=p:dimension('DurationEvent',tq.Integer)
      p:metric(Event,'at',tq.Hour)
      expect.equal(tq.type_of(duration+Event.at),tq.Hour)
      expect.equal(tq.type_of(Event.at+duration),tq.Hour)
    end
    expect.equal(tq.type_of(tq.hours(1)+tq.minutes(1)),tq.Minutes)
  end)
  it.skip('types row_number as an integer even on a nullable receiver and validates ordering',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project()
    local Event=p:dimension{name='NumberedEvent',metrics={
      id=tq.returns(tq.Integer),at=tq.returns(tq.Time),maybe=tq.returns(tq.Time| nil),
    }}
    local position=Event.maybe:row_number{order_by={Event.at,Event.id}}
    expect.truthy(S.equal(tq.type_of(position),tq.Integer))
    expect.raises('requires order_by',function() return Event.id:row_number{} end)
    expect.raises('does not accept offset',function() return Event.id:row_number{order_by=Event.id,offset=2} end)
    local Other=p:dimension{name='OtherRow',identity=tq.Integer}
    expect.raises('must have the metric source',function() return Event.id:row_number{order_by=Other.id} end)
  end)
  it('models refinements and overlapping calendar boundaries',function()
    expect.truthy(tq.is_subtype(tq.Year,tq.Month))
    expect.truthy(tq.is_subtype(tq.Day,tq.Minute))
    expect.truthy(S.equal(tq.Day & tq.Hour,tq.Day))
    expect.truthy(S.disjoint(tq.Day,tq.String))
    expect.truthy(S.is_empty(tq.Day & ~tq.Hour))
    expect.falsy(S.disjoint(tq.Week,tq.Month))
    expect.falsy(tq.is_subtype(tq.Week,tq.Month))
    expect.falsy(tq.is_subtype(tq.Month,tq.Week))
    expect.truthy(require('typeql.dimensions.core').check_literal(tq.Week & tq.Month,tq.value(tq.Time,'2026-06-01')))
    expect.falsy(require('typeql.dimensions.core').check_literal(tq.Week & tq.Month,tq.value(tq.Time,'2026-07-01')))
    expect.raises('invalid literal',function() return tq.value(tq.Day,'2026-02-30') end)
    expect.truthy(require('typeql.dimensions.core').check_literal(tq.Day,tq.value(tq.Time,'2024-02-29')))
    expect.falsy(require('typeql.dimensions.core').check_literal(tq.Hour,tq.value(tq.Time,'2026-01-01T01:01:00Z')))
    expect.falsy(require('typeql.dimensions.core').check_literal(tq.Time,'2026-01-01'))
    expect.falsy(require('typeql.dimensions.core').check_literal(tq.String,tq.value(tq.Time,'2026-01-01')))
    expect.truthy(require('typeql.dimensions.core').check_literal(tq.Integer,0))
    expect.falsy(require('typeql.dimensions.core').check_literal(tq.Integer,0.5))
  end)

  it.skip('canonicalizes typed literals without confusing their carriers',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project()
    local dates=p:values('Dates',tq.Time,{'2026-06-01','2026-06-01T00:00:00.000Z'})
    local numbers=p:values('Numbers',tq.Number,table.pack(nil,1,nil,1.0,2,nil))
    local core=require('typeql.dimensions.core')
    local engine=require('typeql.metric')
    expect.equal(#engine.state(core.backing(dates)).plan.rows,1)
    expect.equal(#engine.state(core.backing(numbers)).plan.rows,2)
    local value=tq.value(tq.Time,'2026-06-01')
    expect.truthy(value==tq.value(tq.Day,'2026-06-01T00:00:00Z'))
    expect.truthy(require('typeql.dimensions.core').check_literal(dates,value))
    expect.falsy(require('typeql.dimensions.core').check_literal(tq.String,value))
    local compare=dates.value:eq(value)
    expect.truthy(tq.is_subtype(tq.type_of(compare),tq.Bool))
    expect.contains(tq.compile_sql(tq.result('Comparison',{equal=compare})),'TO_TIMESTAMP_TZ')
  end)

  it('tracks rounding, arithmetic, nullability and conversions',function()
    local ns=tq.namespace('OwnedTemporalScalar')
    ns.Event=tq.dimension(tq.Number)
    ns.Event.with_namespace(ns):declare('id',tq.Integer)
    ns.Event.with_namespace(ns):declare('at',tq.Time)
    ns.Event.with_namespace(ns):declare('maybe',tq.Time | nil)
    ns.Event.with_namespace(ns):declare('duration',tq.Hours)
    ns.Event.with_namespace(ns):declare('minute_shift',tq.Minutes)
    ns.Event.with_namespace(ns):declare('day_shift',tq.Days)
    ns.Event.with_namespace(ns):declare('month_shift',tq.Months)
    ns.Event.with_namespace(ns):declare('year_shift',tq.Years)
    local Event=ns.Event
    local event_time=Event.at
    local hour=event_time:to_hour()
    expect.truthy(S.equal(tq.type_of(hour),tq.Hour))
    expect.truthy(S.equal(tq.type_of(hour:to_minute()),tq.Hour))
    expect.truthy(S.equal(tq.type_of(hour+(Event.duration*2)),tq.Hour))
    expect.truthy(S.equal(tq.type_of((Event.duration*2)+hour),tq.Hour))
    expect.truthy(S.equal(tq.type_of(hour+Event.minute_shift),tq.Minute))
    expect.truthy(S.equal(tq.type_of(Event.at:to_month()+Event.day_shift),tq.Day))
    expect.truthy(S.equal(tq.type_of(Event.at:to_month()+Event.month_shift),tq.Month))
    expect.truthy(S.equal(tq.type_of(Event.at:to_year()+Event.year_shift),tq.Year))
    expect.truthy(S.equal(tq.type_of(hour-hour),tq.Hours))
    expect.truthy(S.equal(tq.type_of(Event.at:to_year()-Event.at:to_month()),tq.Days))
    expect.truthy(S.equal(tq.type_of(Event.duration+Event.duration),tq.Hours))
    expect.truthy(S.equal(tq.type_of(Event.duration+Event.duration),tq.Hours))
    expect.truthy(S.equal(tq.type_of(Event.duration*2),tq.Hours))
    expect.truthy(S.equal(tq.type_of(Event.duration/2),tq.Duration))
    expect.truthy(S.equal(tq.type_of(-Event.duration),tq.Hours))
    expect.truthy(S.equal(tq.type_of(Event.id+1),tq.Integer))
    expect.truthy(S.equal(tq.type_of(Event.id/2),tq.Number))
    expect.truthy(S.equal(tq.type_of(Event.maybe:to_hour()+Event.duration),tq.Hour | nil))
    expect.raises('timestamp',function() return hour+hour end)
    expect.raises('timestamp',function() return hour+1 end)
    expect.raises('timestamp',function() return hour+Event.id end)
  end)

  it('keeps scalar temporal formats, units and arguments',function()
    local ns=tq.namespace('OwnedTemporalConversions')
    ns.Row=tq.dimension(tq.Number)
    ns.Row.with_namespace(ns):declare('date_amount',tq.Number)
    ns.Row.with_namespace(ns):declare('date_text',tq.String)
    ns.Row.with_namespace(ns):declare('date_at',tq.Time)
    ns.Row.with_namespace(ns):declare('date_clock',tq.TimeOfDay)
    ns.Row.with_namespace(ns):declare('date_year',tq.Year)
    local Row=ns.Row
    local epoch=Row.date_amount:to_datetime{unit='millisecond'}
    local parsed=Row.date_text:to_datetime{format='YYYY-MM-DD'}
    local difference=Row.date_at:diff(Row.date_at,{unit='hour'})
    local timezone=Row.date_at:to_timezone('UTC')
    local hour=Row.date_clock:to_hour()
    local year=Row.date_year:to_number()
    expect.truthy(S.equal(tq.type_of(epoch),tq.Time))
    expect.truthy(S.equal(tq.type_of(parsed),tq.Time))
    expect.truthy(S.equal(tq.type_of(difference),tq.Number))
    expect.truthy(S.equal(tq.type_of(timezone),tq.Time))
    expect.truthy(S.equal(tq.type_of(hour),tq.Number))
    expect.truthy(S.equal(tq.type_of(year),tq.Number))
    expect.truthy(S.equal(tq.type_of(Row.date_at:to_time()),tq.TimeOfDay))
    expect.truthy(S.equal(tq.type_of(Row.date_text:to_date{format='YYYY-MM-DD'}),tq.Day))
    expect.raises("to_datetime requires unit",function()return Row.date_amount:to_datetime()end)
    expect.raises('unsupported date difference unit',function()return Row.date_at:diff(Row.date_at,'fortnight')end)
  end)

  it.skip('checks temporal constructors and explicit casts',"step 5: duration constructor anchor and explicit as_type/literal saved calls remain unported",function()
    local p,Event,declarations=fixture()
    local event_time=Event.at
    local hour=event_time:to_hour()
    expect.equal(tq.type_of(hour+tq.hours(2)),tq.Hour)
    expect.equal(tq.type_of(tq.hours(2)+hour),tq.Hour)
    expect.equal(tq.type_of(hour+tq.minutes(1)),tq.Minute)
    expect.equal(tq.type_of(Event.at:to_month()+tq.days(1)),tq.Day)
    expect.equal(tq.type_of(Event.at:to_month()+tq.months(1)),tq.Month)
    expect.equal(tq.type_of(Event.at:to_year()+tq.years(1)),tq.Year)
    expect.equal(tq.type_of(tq.hours(1)+Event.duration),tq.Hours)
    expect.truthy(S.equal(tq.type_of(Event.maybe:to_hour()+tq.hours(1)),tq.Hour | nil))
    expect.raises('integer',function() return tq.months(0.5) end)
    expect.raises('cannot prove',function() return event_time:as_type(tq.Hour) end)
    expect.raises('literal does not belong',function() return event_time:literal('2026-01-01T01:01:00Z',tq.Hour) end)
  end)

  it.skip('retains temporal types through grouping and navigation',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p,Event,declarations=fixture()
    local event_time=Event.at
    local hour=event_time:to_hour()
    expect.equal(tq.type_of(Event.duration:sum{by=hour}),tq.Hours)
    expect.equal(tq.type_of(Event.duration:avg{by=hour}),tq.Duration)
    local Product=tq.Hour*tq.Bool
    expect.truthy(tq.is_subtype(tq.Day*tq.True,Product))
    expect.truthy(S.equal((tq.Hour*tq.Bool)&(tq.Day*tq.Bool),tq.Day*tq.Bool))
  end)

  it.skip('keeps shifted calendar dates compatible with compound lookup keys',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project()
    local Event=p:dimension{name='DatedEvent',metrics={
      day=tq.returns(tq.Day),category=tq.returns(tq.String),value=tq.returns(tq.Number),
    }}
    Event:from(Event:materialized_as{database='test',table='dated_events'})
    local key=tq.tuple{day=Event.day,category=Event.category}
    local total=Event.value:sum{by=key}
    for _,shift in ipairs{Event.day-tq.days(1),tq.days(1)+Event.day,Event.day+tq.months(1)} do
      expect.truthy(S.equal(tq.type_of(shift),tq.Day))
      local found=total:at(tq.tuple{day=shift,category=Event.category})
      local sql=tq.compile_sql(tq.result('Shifted date lookup',{{'value',found}}))
      expect.contains(sql,'CAST(DATEADD(')
      expect.contains(sql,'AS DATE)')
    end
    local hour=Event.day+tq.hours(1)
    expect.truthy(S.equal(tq.type_of(hour),tq.Hour))
    expect.falsy(tq.compile_sql(tq.result('Hourly shift',{{'value',hour}})):find('AS DATE)',1,true))
  end)

  it.skip('uses DATE buckets when looking up stored calendar days',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project()
    local Rate=p:dimension{name='CalendarRate',metrics={day=tq.returns(tq.Day),value=tq.returns(tq.Number)}}
    local Event=p:dimension{name='TimedEvent',metrics={at=tq.returns(tq.Time)}}
    Rate:from(Rate:materialized_as{database='test',table='calendar_rates'})
    Event:from(Event:materialized_as{database='test',table='timed_events'})
    local mapping=Rate.value:min{by=Rate.day}
    for _,name in ipairs{'to_day','to_date','to_week','to_month','to_quarter','to_year'} do
      local bucket=Event.at[name](Event.at)
      local sql=tq.compile_sql(tq.result('Calendar rate',{{'value',mapping:asof(bucket)}}))
      expect.contains(sql,'CAST(DATE')
      expect.contains(sql,'AS DATE)')
    end
    local sql=tq.compile_sql(tq.result('Hourly bucket',{{'hour',Event.at:to_hour()}}))
    expect.falsy(sql:find('AS DATE)',1,true))
  end)

  it.skip('preserves refined columns through queries, enumeration and windows',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p,Event,declarations=fixture()
    local hour=Event.at:to_hour()
    local count=Event:count{by=hour}
    local report=tq.result('Hourly totals',{hour=count._1,total=count})
    expect.truthy(S.equal(tq.type_of(report.hour),tq.Hour))
    expect.truthy(S.equal(tq.type_of(report.total),tq.Integer))
    for _,entry in pairs(report:metrics()) do
      expect.truthy(S.equal(tq.type_of(entry.value),entry.name=='hour' and tq.Hour or tq.Integer))
    end
    local previous=report.total:lag{order_by=report.hour}
    expect.truthy(S.equal(tq.type_of(previous),tq.Integer| nil))
    expect.truthy(S.equal(tq.type_of(report.total-previous),tq.Integer| nil))
    expect.truthy(S.equal(tq.type_of(count:at(hour)),tq.Integer))
  end)

  it.skip('projects component metrics through products and queries ambiguous paths',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project()
    local A=p:dimension('ProductA',tq.String)
    local B=p:dimension('ProductB',tq.String)
    local aid=p:metric(A,'id',tq.String,{inverse=true})
    local bid=p:metric(B,'id',tq.String,{inverse=true})
    local email=p:metric(A,'email',tq.String)
    local total=p:metric(B,'total',tq.Number)
    local product=A*B
    expect.truthy(S.equal(tq.type_of(product.email),tq.String))
    expect.truthy(S.equal(tq.type_of(product.total),tq.Number))
    expect.raises('ambiguous metric id',function() return product.id end)
    expect.truthy(S.equal(tq.type_of(product.left.id),tq.String))
    local nested=(A*B)*p:values('Flags',tq.Bool,{true,false})
    expect.truthy(S.equal(tq.type_of(nested.email),tq.String))
    local entries={}
    for _,entry in ipairs(product:interface().metrics) do entries[entry.name]=entry end
    expect.equal(entries.email.projection[1],'left')
    expect.equal(entries.total.projection[1],'right')
    expect.truthy(entries.id.error)
  end)

  it.skip('compiles finite set operations, self products and nested products',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local old=arg;arg={'--check'}
    local demo=dofile('examples/dimensions/builtins.lua')
    arg=old
    expect.contains(tq.compile_sql(demo.queries.grid),'CROSS JOIN')
    expect.contains(tq.compile_sql(demo.queries.nested),'CROSS JOIN')
    local sql=tq.compile_sql(demo.queries.temporal)
    expect.contains(sql,"CONVERT_TIMEZONE('UTC'")
    expect.contains(sql,'DAYOFWEEKISO')
    expect.contains(sql,"DATEADD('month'")
    expect.falsy(sql:find('WHERE',1,true)) -- Nullable hour remains a column.
  end)
end)
