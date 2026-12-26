local expect=require('spec.support')
local tq=require('typeql')
tq.use('OwnedTemporalConversions')

describe('Built-in dimensions and temporal precision',function()
  it('constructs nullable windows and validates ordering',function()
    local ns=tq.namespace('OwnedWindows')
    ns.Event=tq.dimension{key = tq.Integer}
    ns.Other=tq.dimension{key = tq.Integer}
    local Event=ns.Event:with_namespace(ns)
    local Other=ns.Other:with_namespace(ns)
    Event:declare('identifier',tq.Integer)
    Event:declare('at',tq.Time)
    Other:declare('identifier',tq.Integer)
    local native=require('typeql.native')
    native.construction_scope(function()
      return Event.maybe:row_number{order_by={Event.at,Event.identifier}},
             Event.at:lag{order_by=Event.identifier,partition_by={Event.at},offset=2}
    end)
    expect.raises_exact('row_number requires order_by',function() return Event.identifier:row_number{} end)
    expect.raises_exact('order_by expects a metric or a list of metrics, not named keys',function() return Event.identifier:row_number{order_by={first=Event.at}} end)
    expect.raises_exact('row_number does not accept offset',function() return Event.identifier:row_number{order_by=Event.identifier,offset=2} end)
    expect.raises_exact('row_number order_by must have the metric source',function() return Event.identifier:row_number{order_by=Other.identifier} end)
    expect.raises_exact('lag partition_by must have the metric source',function() return Event.identifier:lag{order_by=Event.identifier,partition_by=Other.identifier} end)
    for _,offset in ipairs{0,-1,1.5,'two',Event.identifier} do
      expect.raises_exact('lag offset must be a positive integer',function() return Event.identifier:lag{order_by=Event.identifier,offset=offset} end)
    end
  end)
  it('constructs top category labels',function()
    local ns=tq.namespace('OwnedTopCategories')
    ns.Reading=tq.dimension{key = tq.Integer}
    local Reading=ns.Reading:with_namespace(ns)
    Reading:declare('category',tq.String | nil)
    Reading:declare('score',tq.Number | nil)
    local native=require('typeql.native')
    native.construction_scope(function()
      return Reading.category:top{by=Reading.score,other='Other'},
             Reading.category:top{by=Reading.score,limit=2}
    end)
  end)
  it('validates calendar literal boundaries',function()
    expect.raises_exact("invalid literal for Day: '2026-02-30'",function() return tq.value(tq.Day,'2026-02-30') end)
  end)

  it('uses typed temporal literals in symbolic comparisons',function()
    local value=tq.value(tq.Time,'2026-06-01')
    local out=tq.Unit:with_namespace(tq.file_namespace('typed_literals'))
    out.stamp=value
    out.equal=out.stamp:eq(tq.value(tq.Time,'2026-06-01T00:00:00Z'))
  end)

  it('rejects timestamp arithmetic with a timestamp or number instead of a duration',function()
    local ns=tq.namespace('OwnedTemporalScalar')
    ns.Event=tq.dimension{key = tq.Integer}
    ns.Event:with_namespace(ns):declare('identifier',tq.Integer)
    ns.Event:with_namespace(ns):declare('at',tq.Time)
    local Event=ns.Event:with_namespace(ns)
    local event_time=Event.at
    local hour=event_time:to_hour()
    expect.raises_exact('a timestamp accepts a duration; timestamp + timestamp is undefined',function() return hour+hour end)
    expect.raises_exact('a timestamp accepts a duration; timestamp + timestamp is undefined',function() return hour+1 end)
    expect.raises_exact('a timestamp accepts a duration; timestamp + timestamp is undefined',function() return hour+Event.identifier end)
  end)

  it('validates scalar temporal format and unit options',function()
    local ns=tq.namespace('OwnedTemporalConversions')
    ns.Row=tq.dimension{key = tq.Integer}
    ns.Row:with_namespace(ns):declare('date_amount',tq.Number)
    ns.Row:with_namespace(ns):declare('date_at',tq.Time)
    local Row=ns.Row
    expect.raises_exact("to_datetime requires unit = 'second' or 'millisecond'",function()return Row.date_amount:to_datetime()end)
    expect.raises_exact('unsupported date difference unit fortnight',function()return Row.date_at:diff(Row.date_at,'fortnight')end)
  end)

  it('checks temporal constructors and explicit casts',function()
    local ns=tq.file_namespace('typed_casts')
    ns.Event=tq.dimension{key = tq.Integer}
    local Event=ns.Event:with_namespace(ns)
    Event:declare('at',tq.Time)
    local event_time=Event.at
    expect.raises_exact('duration count must be a finite integer',function() return tq.months(0.5) end)
    expect.raises_exact('as_type cannot prove Hour; use a conversion or rounding operation',function() return event_time:as_type(tq.Hour) end)
    expect.raises_exact("literal does not belong to the declared dimension: invalid literal for Hour: '2026-01-01T01:01:00Z'",function() return event_time:literal('2026-01-01T01:01:00Z',tq.Hour) end)
  end)


  -- 5.1 disposition: compiles finite set operations, self products and nested products.
  -- Saved catalog SQL behavior is active in declarations_api; removed data-read,
  -- p:values or inferred-from-rows constructors are not a second public API.

end)
