local tq = require('typeql')
local null = require('typeql.json').null
return function()
  local p = tq.project()
  local Rate = p:dimension{name='HistoricalRate',metrics={
    day=tq.returns(tq.Number),value=tq.returns(tq.Number|tq.Null),
  }}
  local Event = p:dimension{name='RateEvent',metrics={
    id=tq.returns(tq.Number),day=tq.returns(tq.Number|tq.Null),
  }}
  local rates=p:table('RateHistory',{day=Rate.day,value=Rate.value})
  local events=p:table('RateEvents',{id=Event.id,day=Event.day})
  Rate:from(rates); Event:from(events)
  local mapping=Rate.value:min{by=Rate.day}
  local empty=Rate:filter(Rate.day:lt(0))
  local empty_mapping=empty.value:min{by=empty.day}
  local filled=Event:assign{
    previous=mapping:asof(Event.day),
    filled=mapping:asof(Event.day,{fallback='next'}),
    exact=mapping:at(Event.day),
    empty=empty_mapping:asof(Event.day,{fallback='next'}),
  }
  local renamed=filled:rename{filled='rate'}
  renamed=renamed:filter(renamed.id:gte(1))

  return {project=p,tables={rates=rates,events=events},mapping=mapping,event=Event,
    queries={lookup=filled:select{'id','day','previous','filled','exact','empty'},renamed=renamed:select{'id','rate'},
      aggregate=filled.filled:sum()},
    rows={rates={{day=1,value=0},{day=2},{day=4,value=40},{day=6,value=60}},
      events={{id=1,day=0},{id=2,day=1},{id=3,day=2},{id=4,day=3},
        {id=5,day=4},{id=6,day=5},{id=7,day=8},{id=8},{id=9,day=5}}},
    expected={lookup={
      {1,0,null,0,null,null},{2,1,0,0,0,null},{3,2,0,0,null,null},
      {4,3,0,0,null,null},{5,4,40,40,40,null},{6,5,40,40,null,null},
      {7,8,60,60,null,null},{8,null,null,null,null,null},{9,5,40,40,null,null},
    },renamed={{1,0},{2,0},{3,0},{4,0},{5,40},{6,40},{7,60},{8,null},{9,40}},aggregate={{180}}}}
end
