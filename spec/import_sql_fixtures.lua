local tq=require('typeql')
local null=require('typeql.json').null
return function()
  local p=tq.project()
  local A=p:dimension{name='ImportA',metrics={id=tq.returns(tq.Number),amount=tq.returns(tq.Number),backend=tq.returns(tq.String)}}
  local B=p:dimension{name='ImportB',metrics={id=tq.returns(tq.String),amount=tq.returns(tq.Number),extra=tq.returns(tq.Bool)}}
  local a=p:table('ImportA',{id=A.id,amount=A.amount,backend=A.backend})
  local b=p:table('ImportB',{id=B.id,amount=B.amount,extra=B.extra})
  A:from(a);B:from(b)
  local branches={A,B}
  local public=tq.one_of(branches,{name='Imported',import={{'id','amount'},'extra','amount'}})
  local diagnostic=tq.one_of(branches,{name='Diagnostic',import={{'id'},'backend'}})
  local empty=tq.one_of(branches,{name='NoImports',import={}})
  local filtered=public:filter(public.amount:gt(1)):named('FilteredImports')
  local assigned=filtered:assign{twice=filtered.amount*2}
  local renamed=assigned:rename{twice='double_amount'}
  local Person=p:dimension{name='ImportPerson',identity=tq.String}
  local people=p:table('ImportPeople',{id=Person.id})
  Person:from(people)
  local aliases=Person:alias{user=Person:fact(),user_id=Person:fact()}:import{'id','user','user_id'}
  aliases=aliases:filter(aliases.id:eq('u1'))

  return {project=p,A=A,B=B,public=public,diagnostic=diagnostic,empty=empty,renamed=renamed,
    tables={a=a,b=b,people=people},queries={public=public,diagnostic=diagnostic,empty_count=empty:count(),
      membership=tq.result('Filtered membership',{{'id',Person.id},{'selected',Person:fact():in_(aliases)}}),
      identity_aliases=Person:filter(Person:fact():isin(aliases)):select{'id'},
      filtered=renamed:select{'amount','double_amount'}},
    rows={a={{id=1,amount=2,backend='hidden'},{id=1,amount=2,backend='hidden'}},
      b={{id='b',amount=3,extra=true}},people={{id='u1'},{id='u2'}}},expected={
      identity_aliases={{'u1'}},membership={{'u1',true},{'u2',false}},
      public={{'1.0',2,null},{'1.0',2,null},{'"b"',3,true}},
      diagnostic={{'1.0','hidden'},{'1.0','hidden'},{'"b"',null}},
      empty_count={{3}},filtered={{2,4},{2,4},{3,6}},
    }}
end
