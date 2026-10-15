-- Golden cases use the same public API as application declarations.
local tq=require('typeql')
return function(name)
  local fixture=require('spec.sql_fixtures')()
  if name=='relation' then return fixture.project,fixture.queries.join end
  if name=='metric_relation' then return fixture.project,fixture.queries.pullback end
  if name=='union' then return fixture.project,fixture.queries.union end
  local Sale=fixture.Sale
  local period=Sale.at:parameter('event_period','Dashboard event period')
  local filtered=Sale:filter(period:contains(Sale.at),Sale.amount:gt(0))
  local day=filtered.at:to_day()
  local events=filtered:count{by=day}
  local amount=filtered.amount:sum{by=day}
  return fixture.project,tq.result('Daily successful events',{{'day',amount._1},{'events',events},{'amount',amount},{'average',amount/events}})
end
