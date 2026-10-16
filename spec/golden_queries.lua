-- Golden cases use the same public API as application declarations.
local tq=require('typeql')
return function(name)
  local fixture=require('spec.sql_fixtures')()
  if name=='relation' then return fixture.project,fixture.queries.join end
  if name=='metric_relation' then return fixture.project,fixture.queries.pullback end
  if name=='union' then return fixture.project,fixture.queries.union end
  local Reading=fixture.Reading
  local period=Reading.at:parameter('time_range','Reading time range')
  local filtered=Reading:filter(period:contains(Reading.at),Reading.value:gt(0))
  local day=filtered.at:to_day()
  local readings=filtered:count{by=day}
  local value=filtered.value:sum{by=day}
  return fixture.project,tq.result('Daily positive readings',{{'day',value._1},{'readings',readings},{'value',value},{'average',value/readings}})
end
