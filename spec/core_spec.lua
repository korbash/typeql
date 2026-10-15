local tq=require('typeql')
local expect=require('spec.native_support')
local D=require('typeql.dimensions.core')
local E=require('typeql.metric')
local T=require('typeql.types')
local R=require('typeql.result_type')
describe('Canonical dimension representation',function()
  it('uses declaration dimensions directly in fields, results and storage plans',function()
    local p=tq.project()
    local User=p:dimension{name='CanonicalUser',identity=tq.Number}
    local Event=p:dimension{name='CanonicalEvent',metrics={user=tq.returns(User|tq.Null)}}
    local exposed=Event.user
    expect.truthy(E.is_metric(exposed))
    expect.truthy(rawequal(exposed,D.unwrap(exposed)))
    local raw=E.state(exposed)
    expect.equal(raw.type,User)
    expect.equal(raw.returns,User|tq.Null)
    expect.equal(R.scalar(User|tq.Null).type,User)
    expect.truthy(T.is_type(User))
    expect.truthy(rawequal(raw.type,User))
    expect.equal(D.from_legacy_type,nil);expect.equal(D.backend_type,nil)
  end)
  it('keeps ordinary name, kind and property metric names available',function()
    local p=tq.project()
    local A=p:dimension{name='MetricNames',identity=tq.String,metrics={name=tq.returns(tq.String),kind=tq.returns(tq.Number),property=tq.returns(tq.Bool)}}
    expect.equal(tq.type_of(A.name),tq.String)
    expect.equal(tq.type_of(A.kind),tq.Number)
    expect.equal(tq.type_of(A.property),tq.Bool)
    A:from(p:table('MetricNamesStorage',{id=A.id,name=A.name,kind=A.kind,property=A.property},{database='test',table='names'}))
    expect.contains(tq.compile_sql(A),'"PROPERTY"')
  end)
  it('isolates identical finite dimensions across independent projects',function()
    local first=tq.project();local second=tq.project()
    local A=first:dimension{name='FiniteFirst',one_of={{id='same',label='First'}}}
    local B=second:dimension{name='FiniteSecond',one_of={{id='same',label='Second'}}}
    expect.truthy(tq.contains(tq.type_of(A.label),'First'))
    expect.falsy(tq.contains(tq.type_of(A.label),'Second'))
    expect.truthy(tq.contains(tq.type_of(B.label),'Second'))
    expect.contains(tq.compile_sql(A.label),"'First'")
    expect.contains(tq.compile_sql(B.label),"'Second'")
  end)
  it('constructs arithmetic through one native operation and reuses literal handles',function()
    local p=tq.project()
    local Item=p:dimension{name='AtomicItem',identity=tq.String,metrics={amount=tq.returns(tq.Number)}}
    local amount=Item.amount
    local warm=amount*2
    local native=require('typeql.native')
    local original=native.request
    local calls={}
    native.request=function(request) calls[#calls+1]=request.operation;return original(request) end
    local ok,result=pcall(function() return amount*2 end)
    native.request=original
    if not ok then error(result) end
    expect.equal(#calls,1);expect.equal(calls[1],'metric_binary')
    local A=require('typeql.ast')
    expect.equal(A.id(E.state(warm).expression.right),A.id(E.state(result).expression.right))
    expect.truthy(tq.is_subtype(tq.type_of(result),tq.Number))
  end)
  it('shares one return contract between schema and navigation',function()
    local C=require('typeql.contract')
    local c=tq.returns(tq.Number,{nullable=true,doc='Shared contract'})
    local p=tq.project()
    local Item=p:dimension{name='ContractItem',identity=tq.String,metrics={amount=c}}
    local descriptor=T.property(Item,'amount')
    expect.truthy(C.is_field(c));expect.truthy(rawequal(C.state(descriptor).contract,c))
    expect.truthy(R.is_nullable(tq.type_of(Item.amount)))
    expect.equal(descriptor.doc,'Shared contract')
  end)
  it('keeps nested result fields when applying a local metric',function()
    local p=tq.project()
    local Item=p:dimension{name='NestedMetricItem',identity=tq.String}
    Item:from(p:table('NestedMetricItems',{id=Item.id}))
    local summary=tq.result('Summary',{{'count',Item:count()}})
    local report=tq.result('Report',{{'summary',summary}})
    expect.equal(E.state(D.unwrap(report.summary)).shape,'row')
    expect.truthy(tq.is_subtype(tq.type_of(report.summary.count),tq.Number))
    expect.contains(tq.compile_sql(report.summary.count),'COUNT(')
  end)
  it('keeps unused sibling fields out of a scalar dependency',function()
    local p=tq.project()
    local Item=p:dimension{name='UnusedSiblingItem',identity=tq.String,metrics={hidden=tq.returns(tq.Number,{unused=true})}}
    Item:from(p:table('UnusedSiblingItems',{id=Item.id}))
    expect.truthy(tq.compile_sql(tq.result('Identity only',{{'id',Item.id}})))
    expect.raises('unused',function() tq.result('Hidden',{{'hidden',Item.hidden}}) end)
  end)
  it('retains public grouping handles after collecting temporary adapters',function()
    local p=tq.project()
    local Item=p:dimension{name='GcGroupingItem',identity=tq.String,metrics={amount=tq.returns(tq.Number)}}
    local amount=Item.amount:sum{by=Item.id}
    local expression=E.state(amount).expression
    collectgarbage('collect');collectgarbage('collect')
    expect.truthy(rawequal(E.from_expression(expression),amount))
  end)
  it('does not expose removed constructors or a compatibility entry point',function()
    local p=tq.project()
    for _,name in ipairs{'base','model','schema','types','semantic_type','semantic_relation','semantic_sum','finite_relation','bind_type','bind_relation','extend_type','register_capability','conversion','source','sources','diagnostics'} do expect.equal(p[name],nil,name) end
    local path=package.searchpath('typeql.internal',package.path)
    expect.equal(path,nil)
    expect.raises('use metrics',function() p:dimension{name='RemovedRelations',relations={}} end)
    expect.raises('use metrics',function() p:derive{name='RemovedFields',fields={}} end)
  end)
end)
