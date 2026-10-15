local tq=require('typeql')
local null=require('typeql.json').null
return function()
  local p=tq.project()
  local Currency=p:dimension{name='MoneyCurrency',one_of={'rub','usd'}}
  local money=tq.product{amount=tq.Number|tq.Null,currency=Currency|tq.Null}
  local A=p:dimension{name='MoneyA',metrics={id=tq.returns(tq.Number),price=tq.returns(money),nested=tq.returns(tq.product{price=money,enabled=tq.Bool})}}
  local B=p:dimension{name='MoneyB',metrics={id=tq.returns(tq.String),price=tq.returns(tq.product{amount=tq.Number,currency=Currency}),only_b=tq.returns(tq.Bool)}}
  local a=p:table('MoneyA',{
    id=A.id,amount=A.price.amount,currency=A.price.currency,
    nested_amount=A.nested.price.amount,nested_currency=A.nested.price.currency,flag=A.nested.enabled,
  })
  local b=p:table('MoneyB',{id=B.id,amount=B.price.amount,currency=B.price.currency,only_b=B.only_b})
  A:from(a);B:from(b)
  local union=tq.one_of({A,B},{name='MoneyUnion'})
  local doubled=A:assign{price=tq.tuple{amount=A.price.amount*2,currency=A.price.currency}}

  return {project=p,tables={A=a,B=b},dimensions={A=A,B=B,union=union},queries={
    scalar=tq.result('Money components',{{'amount',A.price.amount},{'currency',A.price.currency}}),
    nested=tq.result('Nested roundtrip',{{'amount',A.nested.price.amount},{'currency',A.nested.price.currency},{'flag',A.nested.enabled}}),
    doubled=tq.result('Derived product',{{'amount',doubled.price.amount},{'currency',doubled.price.currency}}),
    money_union=tq.result('Heterogeneous union',{{'amount',union.price.amount},{'currency',union.price.currency},{'only_b',union.only_b}}),
    identifiers=tq.result('Preserved scalar representations',{{'id',union.id}}),
  },rows={
    A={{id=1,amount=0,currency='rub',nested_amount=12.5,nested_currency='usd',flag=false},{id=2,currency='usd',nested_amount=0,nested_currency='rub',flag=true}},
    B={{id='two',amount=7,currency='usd',only_b=true}},
  },expected={
    scalar={{0,'rub'},{null,'usd'}},nested={{12.5,'usd',false},{0,'rub',true}},
    doubled={{0,'rub'},{null,'usd'}},money_union={{0,'rub',null},{null,'usd',null},{7,'usd',true}},
    -- JSON representation of Snowflake VARIANT values in the execution fixture.
    identifiers={{'1.0'},{'2.0'},{'"two"'}},
  }}
end
