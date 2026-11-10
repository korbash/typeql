local tq=require('typeql')
local null=require('typeql.json').null
return function()
  local p=tq.project()
  local R=p:dimension{name='ValueRows',metrics={id=tq.returns(tq.Integer),amount=tq.returns(tq.Number|tq.Null)}}
  local storage=p:table('ValueRows',{id=R.id,amount=R.amount})
  R:from(storage)
  local function declaration(old)
    local function constant(v) if old then return R.amount:literal(v) end;return v end
    return p:derive{name=old and 'AnchoredValues' or 'PlainValues',metrics={id=R.id,
      amount=R.amount,zero=constant(0),flag=constant(false),note=constant(''),
      price=tq.tuple{amount=R.amount,currency=constant('usd')},
      fixed=tq.tuple{amount=constant(0),currency=constant('usd')}}}
  end
  local function output(d)
    return tq.result('Values',{{'id',d.id},{'amount',d.amount},{'zero',d.zero},{'flag',d.flag},{'note',d.note},
      {'price_amount',d.price.amount},{'currency',d.price.currency},{'fixed_amount',d.fixed.amount},{'fixed_currency',d.fixed.currency}})
  end
  local expected={{1,12,0,false,'',12,'usd',0,'usd'},{2,null,0,false,'',null,'usd',0,'usd'},
    {3,0,0,false,'',0,'usd',0,'usd'}}
  local explicit=p:derive{name='ExplicitValues',source=R,metrics={zero=0,flag=false}}
  local assigned=R:assign{zero=0,flag=false,note=''}
  return {project=p,tables={ValueRows=storage},rows={ValueRows={{id=1,amount=12},{id=2},{id=3,amount=0}}},
    queries={plain=output(declaration(false)),anchored=output(declaration(true)),
      cases=tq.result('Case constants and row sources',{{'id',R.id},
        {'flag',tq.case({{when=R.amount:gt(0),then_value=false}},true)},
        {'skipped',tq.case({{when=false,then_value=999}},R.amount)},
        {'nullable',tq.case({{when=R.amount:gt(0),then_value=nil}},0)}}),
      explicit=tq.result('Explicit',{{'zero',explicit.zero},{'flag',explicit.flag}}),
      assigned=tq.result('Assigned',{{'id',assigned.id},{'zero',assigned.zero},{'flag',assigned.flag},{'note',assigned.note}})},
    expected={plain=expected,anchored=expected,cases={{1,false,12,null},{2,true,null,0},{3,true,0,0}},explicit={{0,false},{0,false},{0,false}},
      assigned={{1,0,false,''},{2,0,false,''},{3,0,false,''}}}}
end
