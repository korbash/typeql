local tq=require('typeql')
local null=require('typeql.json').null
return function()
  local p=tq.project()
  local Events=p:dimension{name='ProjectionEvents'}
  p:metrics(Events,{label=tq.returns(tq.String|tq.Null),amount=tq.returns(tq.Number)})
  local Flags=p:dimension{name='ProjectionFlags'}
  p:metrics(Flags,{enabled=tq.returns(tq.Bool)})
  local events=p:table('Events',{label=Events.label,amount=Events.amount})
  local flags=p:table('Flags',{enabled=Flags.enabled})
  Events:from(events);Flags:from(flags)
  local double=p:metric(Events,'double',tq.Number,function(event) return event.amount*2 end)
  local grid=tq.product{event=Events,flag=Flags}
  local nested=tq.product{grid=grid,tag=p:values('Tags',tq.String,{'x','y'})}

  return {project=p,tables={Events=events,Flags=flags},queries={
    grid=tq.result('Product',{ {'label',grid.label},{'amount',grid.amount},{'enabled',grid.enabled},{'double',grid.double} }),
    nested=tq.result('Nested product',{{'amount',nested.amount},{'flag',nested.enabled},{'tag',nested.tag}}),
  },rows={Events={{label='a',amount=1},{amount=2}},Flags={{enabled=false},{enabled=true}}},expected={
    grid={{'a',1,false,2},{'a',1,true,2},{null,2,false,4},{null,2,true,4}},
    nested={{1,false,'x'},{1,false,'y'},{1,true,'x'},{1,true,'y'},{2,false,'x'},{2,false,'y'},{2,true,'x'},{2,true,'y'}},
  }}
end
