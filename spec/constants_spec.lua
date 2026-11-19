local expect=require('spec.native_support')
local tq=require('typeql')
local D=require('typeql.dimensions.core')
local S=D.sets
local function exact(value, literal)
  expect.equal(tq.type_of(value),S.literal(literal,require('typeql.types').for_literal(literal)))
end
describe('Lua constants',function()
  it('constructs owned tuple and pair values with exact falsy literals',function()
    local tuple=tq.tuple{amount=0,flag=false,note=''}
    expect.equal(tq.type_of(tuple),tq.product{amount=S.literal(0,tq.Number),flag=tq.False,note=S.literal('',tq.String)})
    expect.falsy(tq.source_of(tuple))
    local pair=tq.pair(0,false)
    expect.equal(tq.type_of(pair),S.literal(0,tq.Number)*tq.False)
    expect.falsy(tq.source_of(pair))
    local borrowed=tq.tuple
    expect.equal(tq.type_of(borrowed(0,false)),S.literal(0,tq.Number)*tq.False)
  end)

  it('keeps exact source-free tuple values including false and empty strings',function()
    local v=tq.tuple{amount=0,currency='usd',flag=false,note=''}
    exact(v.amount,0);exact(v.currency,'usd');exact(v.flag,false);exact(v.note,'')
    expect.falsy(tq.source_of(v))
    local pair=tq.pair(0,false)
    expect.falsy(tq.source_of(pair))
    expect.equal(tq.type_of(0),S.literal(0,tq.Number))
    expect.equal(tq.type_of(false),tq.False)
    expect.equal(tq.type_of(''),S.literal('',tq.String))
    local unit=tq.Unit.with_namespace(tq.file_namespace('constant_case'))
    unit.anchor=nil
    local zero=unit.anchor:is():choose(0,0)
    expect.truthy(S.subtype(tq.type_of(zero:case{{false,1},default=0}),tq.Number))
  end)
  it('includes mixed tuples in either field order and displays constants on an explicit domain',function()
    local schema=tq.file_namespace('constant_table')
    schema.Row=tq.dimension(tq.Number)
    local Row=schema.Row.with_namespace(schema)
    Row:declare('id',tq.Number,{inverse=true})
    Row:declare('optional',tq.Number|nil)
    require('spec.saved_support').bind(Row,{'id','optional'},'constant_table')
    local out=Row.with_namespace(tq.file_namespace('constant_fields'))
    local first=tq.tuple{amount=Row.optional,currency='usd'}
    local second=tq.tuple{a='usd',z=Row.optional}
    local fixed=tq.tuple{amount=0,currency='usd'}
    expect.equal(tq.type_of(fixed.amount+Row.optional),tq.Number|nil)
    local flag=tq.tuple{flag=false,note=''}
    expect.truthy(S.subtype(tq.type_of(flag.flag:choose(0,Row.optional)),tq.Number|nil))
    exact(first.currency,'usd')
    exact(second.a,'usd')
    out.zero=0
    out.flag=false
    out.note=''
    out.price=first
    out.fixed=fixed
    expect.equal(tq.type_of(out.zero),tq.Number)
    expect.equal(tq.type_of(out.flag),tq.Bool)
    expect.equal(tq.type_of(out.note),tq.String)
    exact(out.fixed.currency,'usd')
    local sql=tq.compile_sql(out)
    expect.contains(sql,'"constant_table"')
    expect.contains(sql,'ARRAY_CONSTRUCT(')
    expect.falsy(sql:find('JOIN',1,true))
    expect.falsy(sql:find('WHERE',1,true))
  end)
end)
