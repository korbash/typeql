local expect=require('spec.support')
local tq=require('typeql')
local S=require('typeql.dimensions.set')
tq.use('OwnedTemporalConversions')

describe('Built-in dimensions and temporal precision',function()
  it('constructs one duration without a barrier and reuses it across domains',function()
    local native=require('typeql.native')
    local before=native.transport_totals().construction_barriers
    native.construction_scope(function()
      local shift=tq.hours(1)
      for i=1,2 do
        local ns=tq.file_namespace('hour_receiver_'..i)
        local Event=tq.dimension(tq.Number)
        ns.Event=Event
        local row=Event.with_namespace(ns)
        row:declare('at',tq.Hour)
        row.left=shift+row.at
        row.right=row.at+shift
      end
      local duration=tq.Unit.with_namespace(tq.file_namespace('duration_result'))
      duration.elapsed=shift+tq.minutes(1)
    end)
    expect.equal(native.transport_totals().construction_barriers,before)
  end)
  it('constructs nullable windows without barriers and validates ordering',function()
    local ns=tq.namespace('OwnedWindows')
    ns.Event=tq.dimension(tq.Integer)
    ns.Other=tq.dimension(tq.Integer)
    local Event=ns.Event.with_namespace(ns)
    local Other=ns.Other.with_namespace(ns)
    Event:declare('id',tq.Integer)
    Event:declare('at',tq.Time)
    Other:declare('id',tq.Integer)
    local native=require('typeql.native')
    local before=native.transport_totals().construction_barriers
    native.construction_scope(function()
      return Event.maybe:row_number{order_by={first=Event.at,second=Event.id}},
             Event.at:lag{order_by=Event.id,partition_by={Event.at},offset=2}
    end)
    expect.equal(native.transport_totals().construction_barriers,before)
    expect.raises('requires order_by',function() return Event.id:row_number{} end)
    expect.raises('does not accept offset',function() return Event.id:row_number{order_by=Event.id,offset=2} end)
    expect.raises('must have the metric source',function() return Event.id:row_number{order_by=Other.id} end)
    expect.raises('must have the metric source',function() return Event.id:lag{order_by=Event.id,partition_by=Other.id} end)
    for _,offset in ipairs{0,-1,1.5,'two',Event.id} do
      expect.raises('lag offset must be a positive integer',function() return Event.id:lag{order_by=Event.id,offset=offset} end)
    end
  end)
  it('constructs top category labels without semantic barriers',function()
    local ns=tq.namespace('OwnedTopCategories')
    ns.Reading=tq.dimension(tq.Integer)
    local Reading=ns.Reading.with_namespace(ns)
    Reading:declare('category',tq.String | nil)
    Reading:declare('score',tq.Number | nil)
    local native=require('typeql.native')
    local before=native.transport_totals().construction_barriers
    native.construction_scope(function()
      return Reading.category:top{by=Reading.score,other='Other'},
             Reading.category:top{by=Reading.score,limit=2}
    end)
    expect.equal(native.transport_totals().construction_barriers,before)
  end)
  it('models refinements and overlapping calendar boundaries',function()
    expect.truthy(S.equal(tq.Day & tq.Hour,tq.Day))
    expect.truthy(S.disjoint(tq.Day,tq.String))
    expect.truthy(S.is_empty(tq.Day & ~tq.Hour))
    expect.falsy(S.disjoint(tq.Week,tq.Month))
    expect.raises('invalid literal',function() return tq.value(tq.Day,'2026-02-30') end)
  end)

  it('canonicalizes typed literals without confusing their carriers',function()
    local value=tq.value(tq.Time,'2026-06-01')
    expect.truthy(value==tq.value(tq.Day,'2026-06-01T00:00:00.000+00:00'))
    expect.falsy(value==tq.value(tq.String,'2026-06-01'))
    expect.truthy(tq.value(tq.Number,1)==tq.value(tq.Number,1.0))
    local out=tq.Unit.with_namespace(tq.file_namespace('typed_literals'))
    out.stamp=value
    out.equal=out.stamp:eq(tq.value(tq.Time,'2026-06-01T00:00:00Z'))
  end)

  it('rejects timestamp arithmetic with a timestamp or number instead of a duration',function()
    local ns=tq.namespace('OwnedTemporalScalar')
    ns.Event=tq.dimension(tq.Number)
    ns.Event.with_namespace(ns):declare('id',tq.Integer)
    ns.Event.with_namespace(ns):declare('at',tq.Time)
    local Event=ns.Event.with_namespace(ns)
    local event_time=Event.at
    local hour=event_time:to_hour()
    expect.raises('timestamp',function() return hour+hour end)
    expect.raises('timestamp',function() return hour+1 end)
    expect.raises('timestamp',function() return hour+Event.id end)
  end)

  it('validates scalar temporal format and unit options',function()
    local ns=tq.namespace('OwnedTemporalConversions')
    ns.Row=tq.dimension(tq.Number)
    ns.Row.with_namespace(ns):declare('date_amount',tq.Number)
    ns.Row.with_namespace(ns):declare('date_at',tq.Time)
    local Row=ns.Row
    expect.raises("to_datetime requires unit",function()return Row.date_amount:to_datetime()end)
    expect.raises('unsupported date difference unit',function()return Row.date_at:diff(Row.date_at,'fortnight')end)
  end)

  it('checks temporal constructors and explicit casts',function()
    local ns=tq.file_namespace('typed_casts')
    ns.Event=tq.dimension(tq.Integer)
    local Event=ns.Event.with_namespace(ns)
    Event:declare('at',tq.Time)
    local event_time=Event.at
    expect.raises('integer',function() return tq.months(0.5) end)
    expect.raises('cannot prove',function() return event_time:as_type(tq.Hour) end)
    expect.raises('literal does not belong',function() return event_time:literal('2026-01-01T01:01:00Z',tq.Hour) end)
  end)


  -- 5.1 disposition: compiles finite set operations, self products and nested products.
  -- Saved catalog SQL behavior is active in declarations_api; removed data-read,
  -- p:values or inferred-from-rows constructors are not a second public API.

end)
