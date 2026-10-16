local tq=require('typeql')
local json=require('typeql.json')

return function()
  local p=tq.project()
  local Kind=p:dimension{name='Kind',one_of={
    {id='interactive',name='Interactive',comment='Handles requests'},
    {id='worker',name='Worker',comment='Runs background jobs'},
  }}
  local Flags=p:dimension{name='Flags',one_of={
    {id=false,label='Off',enabled=false,amount=0,note=''},
    {id=true,label='On',enabled=true,amount=1},
  }}
  local InputKind=p:dimension{name='InputKind',one_of={'interactive','worker','unknown'}}
  local kind_name=require('typeql.dimensions.core').state(Kind.name).decl
  local User=p:dimension{name='Human',identity=tq.String}
  p:metrics(User,{email=tq.returns(tq.String)})
  local Bot=p:dimension{name='Robot',identity=tq.String}
  p:metrics(Bot,{bot_type=tq.returns(Kind)})
  local Actor=p:dimension{name='Actor',one_of={User,Bot}}
  local Service=p:dimension{name='Service',identity=tq.String}
  local AnyActor=p:dimension{name='AnyActor',one_of={Actor,Service}}
  User:from(p:catalog{name='Humans',metrics={id=tq.returns(User),email=tq.returns(tq.String)},rows={
    {id='human',email='human@example.test'}, {id='shared',email='shared@example.test'},
  }})
  Bot:from(p:catalog{name='Robots',metrics={id=tq.returns(Bot),bot_type=tq.returns(Kind)},rows={
    {id='bot',bot_type='worker'}, {id='shared',bot_type='interactive'},
  }})
  Service:from(p:catalog{name='Services',metrics={id=tq.returns(Service)},rows={{id='service'}}})
  local Deal=p:dimension{name='Deal',identity=tq.Number}
  p:metrics(Deal,{actor=tq.returns(Actor|tq.Null)})
  Deal:from(p:catalog{name='Deals',metrics={id=tq.returns(Deal),actor=tq.returns(Actor|tq.Null)},rows={
    {id=1,actor='human'},{id=2,actor='bot'},{id=3},{id=4,actor='absent'},
  }})
  local function actors(d)
    return tq.result('Actors',{{'id',d.id},{'kind',d.bot_type}})
  end
  local queries={
    kinds=Kind.id,
    kind_details=tq.result('Kind descriptions',{{'kind',Kind.id},{'name',Kind.name},{'comment',Kind.comment}}),
    flags=tq.result('Flag metadata',{{'value',Flags.id},{'label',Flags.label},{'enabled',Flags.enabled},{'amount',Flags.amount},{'note',Flags.note}}),
    partial_names=tq.result('Names on a wider input',{{'kind',InputKind:fact()},{'name',kind_name(InputKind:fact())}}),
    actors=actors(Actor),
    nested=actors(AnyActor),
    filtered=actors(Actor:filter(Actor.bot_type:is_not_null())),
    references=tq.result('Actor kinds',{{'id',Deal.id},{'kind',Deal.actor.bot_type}}),
    reference_details=tq.result('Actor descriptions',{{'id',Deal.id},{'name',Deal.actor.bot_type.name},{'comment',Deal.actor.bot_type.comment}}),
    actor_names=tq.result('Names by variant',{{'id',Actor.id},{'name',Actor.bot_type.name}}),
  }

  return {project=p,tables={},queries=queries,User=User,Bot=Bot,Actor=Actor,Kind=Kind,AnyActor=AnyActor,
    expected={
      kinds={{'interactive'},{'worker'}},
      kind_details={{'interactive','Interactive','Handles requests'},{'worker','Worker','Runs background jobs'}},
      flags={{false,'Off',false,0,''},{true,'On',true,1,json.null}},
      partial_names={{'interactive','Interactive'},{'worker','Worker'},{'unknown',json.null}},
      actors={{'human',json.null},{'shared',json.null},{'bot','worker'},{'shared','interactive'}},
      nested={{'human',json.null},{'shared',json.null},{'bot','worker'},{'shared','interactive'},{'service',json.null}},
      filtered={{'bot','worker'},{'shared','interactive'}},
      references={{1,json.null},{2,'worker'},{3,json.null},{4,json.null}},
      reference_details={{1,json.null,json.null},{2,'Worker','Runs background jobs'},{3,json.null,json.null},{4,json.null,json.null}},
      actor_names={{'human',json.null},{'shared',json.null},{'bot','Worker'},{'shared','Interactive'}},
    },
  }
end
