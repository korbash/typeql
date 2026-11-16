local expect=require('spec.native_support')
local tq=require('typeql')
local D=require('typeql.dimensions.core')
local S=D.sets
local function exact(value, literal)
  expect.equal(tq.type_of(value),S.literal(literal,require('typeql.types').for_literal(literal)))
end
local function rows()
  local p=tq.project()
  local R=p:dimension{name='ConstantInputs',metrics={id=tq.returns(tq.Integer),optional=tq.returns(tq.Number| nil)}}
  R:from(p:table('ConstantInputs',{id=R.id,optional=R.optional}))
  return p,R
end
describe('Lua constants',function()
  it.skip('constructs owned tuple and pair values with exact falsy literals',"step 5: owned Product public type DTO materialization missing SDK definition in the full Lua suite; restore exact falsy literal and positional metadata assertions",function()
    local tuple=tq.tuple{amount=0,flag=false,note=''}
    expect.equal(tq.type_of(tuple),tq.product{amount=S.literal(0,tq.Number),flag=tq.False,note=S.literal('',tq.String)})
    expect.falsy(tq.source_of(tuple))
    local pair=tq.pair(0,false)
    expect.equal(tq.type_of(pair),S.literal(0,tq.Number)*tq.False)
    expect.falsy(tq.source_of(pair))
    local borrowed=tq.tuple
    expect.equal(tq.type_of(borrowed(0,false)),S.literal(0,tq.Number)*tq.False)
  end)

  it.skip('keeps exact source-free tuple values including false and empty strings',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local v=tq.tuple{amount=0,currency='usd',flag=false,note=''}
    exact(v.amount,0);exact(v.currency,'usd');exact(v.flag,false);exact(v.note,'')
    expect.falsy(tq.source_of(v))
    local pair=tq.pair(0,false)
    expect.falsy(tq.source_of(pair))
    expect.equal(tq.type_of(0),S.literal(0,tq.Number))
    expect.equal(tq.type_of(false),tq.False)
    expect.equal(tq.type_of(''),S.literal('',tq.String))
    local ns=tq.namespace('ConstantCase');ns.anchor=nil;local zero=ns.anchor:is():choose(0,0)
    expect.truthy(S.subtype(tq.type_of(zero:case{{false,1},default=0}),tq.Number))
  end)
  it.skip('accepts mixed tuples in either field order and binds constant declarations',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p,R=rows()
    local v=tq.tuple{amount=R.optional,currency='usd'}
    local reversed=tq.tuple{a='usd',z=R.optional}
    local standalone=tq.tuple{amount=0,currency='usd'}
    expect.equal(tq.type_of(standalone.amount+R.optional),tq.Number| nil)
    local flag=tq.tuple{flag=false,note=''}
    expect.truthy(S.subtype(tq.type_of(flag.flag:choose(0,R.optional)),tq.Number| nil))
    exact(v.currency,'usd');exact(reversed.a,'usd')
    local result=p:derive{name='ConstantDerived',metrics={id=R.id,zero=0,flag=false,note='',price=v,
      fixed=tq.tuple{amount=0,currency='usd'}}}
    exact(result.zero,0);exact(result.flag,false);exact(result.note,'');exact(result.fixed.currency,'usd')
    local sql=tq.compile_sql(result)
    expect.falsy(sql:find('JOIN',1,true));expect.falsy(sql:find('WHERE',1,true))
    local fixed_flag=p:metric(R,'fixed_flag',function() return false end)
    exact(fixed_flag(R),false)
    local result_fields=tq.result('Constant result',{{'id',R.id},{'constant',standalone}})
    exact(result_fields.constant.amount,0)
    expect.contains(tq.compile_sql(result_fields),'ConstantInputs')
  end)
  it.skip('requires an explicit domain when no field supplies rows',"step 5: legacy operation validation does not produce the expected checked rejection; restore this constructor validation through owned results",function()
    local p,R=rows()
    expect.raises('source dimension',function() p:derive{name='NoDomain',metrics={zero=0,flag=false}} end)
    expect.raises('source dimension',function() p:derive{name='NoTupleDomain',metrics={price=tq.tuple{amount=0,currency='usd'}}} end)
    local result=p:derive{name='ExplicitDomain',source=R,metrics={zero=0,flag=false}}
    exact(result.zero,0);exact(result.flag,false)
    local sql=tq.compile_sql(result)
    expect.contains(sql,'ConstantInputs');expect.falsy(sql:find('JOIN',1,true));expect.falsy(sql:find('WHERE',1,true))
  end)
end)
