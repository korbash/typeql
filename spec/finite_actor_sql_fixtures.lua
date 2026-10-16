local tq=require('typeql')
local json=require('typeql.json')

return function()
  local p=tq.project()
  local Bot=p:dimension{name='FiniteBot',one_of={
    {id='robot',bot_type='worker',comment='Work'},
    {id='shared',bot_type='interactive',comment='Requests'},
    {id='historical',bot_type='worker',comment='Old work'},
  }}
  local User=p:dimension{name='Person',identity=tq.String}
  p:metrics(User,{email=tq.returns(tq.String)})
  local Actor=p:dimension{name='FiniteActor',one_of={User,Bot}}
  local Service=p:dimension{name='Service',identity=tq.String}
  local AnyActor=p:dimension{name='AnyFiniteActor',one_of={Actor,Service}}
  -- A literal domain can participate in more than one independently declared sum.
  local OtherActor=p:dimension{name='OtherFiniteActor',one_of={Service,Bot}}
  User:from(p:catalog{name='People',metrics={id=tq.returns(User),email=tq.returns(tq.String)},rows={
    {id='human',email='human@example.test'},{id='shared',email='shared@example.test'},
  }})
  Service:from(p:catalog{name='Services',metrics={id=tq.returns(Service)},rows={{id='service'}}})
  local Deal=p:dimension{name='DealWithFiniteActor',identity=tq.Number}
  p:metrics(Deal,{actor=tq.returns(Actor|tq.Null)})
  Deal:from(p:catalog{name='FiniteActorDeals',metrics={id=tq.returns(Deal),actor=tq.returns(Actor|tq.Null)},rows={
    {id=1,actor='human'},{id=2,actor='robot'},{id=3},{id=4,actor='unknown'},{id=5,actor='historical'},
  }})
  local projected=p:derive{name='ProjectedBotKinds',metrics={bot_type=Bot.bot_type}}
  local is_bot=p:metric(Actor,'is_bot',tq.Bool,function(actor) return actor:in_(Bot) end)
  local queries={
    bots=tq.result('Finite bots',{{'id',Bot.id},{'kind',Bot.bot_type}}),
    actors=tq.result('Finite actors',{{'id',Actor.id},{'kind',Actor.bot_type}}),
    nested=tq.result('Nested finite actors',{{'id',AnyActor.id},{'kind',AnyActor.bot_type}}),
    references=tq.result('Finite actor references',{{'id',Deal.id},{'kind',Deal.actor.bot_type},{'comment',Deal.actor.comment}}),
    projected=projected,
    reference_flags=tq.result('Finite membership through nullable references',{{'id',Deal.id},{'is_bot',is_bot(Deal.actor)}}),
    bot_flags=tq.result('Finite membership through a sum formula',{{'id',Bot.id},{'is_bot',is_bot(Bot)}}),
    other=tq.result('Another sum',{{'id',OtherActor.id},{'kind',OtherActor.bot_type}}),
  }

  return {project=p,tables={},queries=queries,Bot=Bot,Actor=Actor,AnyActor=AnyActor,projected=projected,
    expected={
      bots={{'robot','worker'},{'shared','interactive'},{'historical','worker'}},
      actors={{'human',json.null},{'shared',json.null},{'robot','worker'},{'shared','interactive'},{'historical','worker'}},
      nested={{'human',json.null},{'shared',json.null},{'robot','worker'},{'shared','interactive'},{'historical','worker'},{'service',json.null}},
      references={{1,json.null,json.null},{2,'worker','Work'},{3,json.null,json.null},{4,json.null,json.null},{5,'worker','Old work'}},
      projected={{'worker'},{'interactive'},{'worker'}},
      reference_flags={{1,false},{2,true},{3,json.null},{4,false},{5,true}},
      bot_flags={{'robot',true},{'shared',true},{'historical',true}},
      other={{'service',json.null},{'robot','worker'},{'shared','interactive'},{'historical','worker'}},
    },
  }
end
