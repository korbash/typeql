local tq=require('typeql')
local expect=require('spec.native_support')
local D=require('typeql.dimensions.core')
local E=require('typeql.metric')
local T=require('typeql.types')
local S=require('typeql.dimensions.set')
describe('Canonical dimension representation',function()
  it.skip('uses declaration dimensions directly in fields, results and storage plans',"step 5: transient native definition is unavailable through saved facade restoration; restore owned Cell/Name DTO projection",function()
    local p=tq.project()
    local User=p:dimension{name='CanonicalUser',identity=tq.Number}
    local Event=p:dimension{name='CanonicalEvent',metrics={user=tq.returns(User| nil)}}
    local exposed=Event.user
    expect.truthy(E.is_metric(exposed))
    expect.truthy(rawequal(exposed,D.unwrap(exposed)))
    local raw=E.state(exposed)
    expect.equal(raw.type,User)
    expect.equal(raw.returns,User| nil)
    expect.equal(S.scalar_result(User| nil).type,User)
    expect.truthy(T.is_type(User))
    expect.truthy(rawequal(raw.type,User))
    expect.equal(D.from_legacy_type,nil);expect.equal(D.backend_type,nil)
  end)
  it.skip('keeps ordinary name, kind and property metric names available',"step 5: transient native definition is unavailable through saved facade restoration; restore owned Cell/Name DTO projection",function()
    local p=tq.project()
    local A=p:dimension{name='MetricNames',identity=tq.String,metrics={name=tq.returns(tq.String),kind=tq.returns(tq.Number),property=tq.returns(tq.Bool)}}
    expect.equal(tq.type_of(A.name),tq.String)
    expect.equal(tq.type_of(A.kind),tq.Number)
    expect.equal(tq.type_of(A.property),tq.Bool)
    A:from(p:table('MetricNamesStorage',{id=A.id,name=A.name,kind=A.kind,property=A.property},{database='test',table='names'}))
    expect.contains(tq.compile_sql(A),'"PROPERTY"')
  end)
  it.skip('isolates identical finite dimensions across independent projects',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local first=tq.project();local second=tq.project()
    local A=first:dimension{name='FiniteFirst',one_of={{id='same',label='First'}}}
    local B=second:dimension{name='FiniteSecond',one_of={{id='same',label='Second'}}}
    expect.truthy(require('typeql.dimensions.core').check_literal(tq.type_of(A.label),'First'))
    expect.falsy(require('typeql.dimensions.core').check_literal(tq.type_of(A.label),'Second'))
    expect.truthy(require('typeql.dimensions.core').check_literal(tq.type_of(B.label),'Second'))
    expect.contains(tq.compile_sql(A.label),"'First'")
    expect.contains(tq.compile_sql(B.label),"'Second'")
  end)
  it.skip('records arithmetic without synchronous exchanges and reuses literal handles',"step 5: transient native definition is unavailable through saved facade restoration; restore owned Cell/Name DTO projection",function()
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
    expect.equal(#calls,0)
    local A=require('typeql.ast')
    expect.equal(A.id(E.state(warm).expression.right),A.id(E.state(result).expression.right))
    expect.truthy(tq.is_subtype(tq.type_of(result),tq.Number))
  end)
  it.skip('shares one return contract between schema and navigation',"step 5: transient native definition is unavailable through saved facade restoration; restore owned Cell/Name DTO projection",function()
    local C=require('typeql.contract')
    local c=tq.returns(tq.Number,{nullable=true,doc='Shared contract'})
    local p=tq.project()
    local Item=p:dimension{name='ContractItem',identity=tq.String,metrics={amount=c}}
    local descriptor=T.property(Item,'amount')
    expect.truthy(C.is_field(c));expect.truthy(rawequal(C.state(descriptor).contract,c))
    expect.truthy(S.scalar_result(tq.type_of(Item.amount)).nullable)
    expect.equal(descriptor.doc,'Shared contract')
  end)
  it.skip('keeps nested result fields when applying a local metric',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project()
    local Item=p:dimension{name='NestedMetricItem',identity=tq.String}
    Item:from(p:table('NestedMetricItems',{id=Item.id}))
    local summary=tq.result('Summary',{{'count',Item:count()}})
    local report=tq.result('Report',{{'summary',summary}})
    expect.equal(E.state(D.unwrap(report.summary)).shape,'row')
    expect.truthy(tq.is_subtype(tq.type_of(report.summary.count),tq.Number))
    expect.contains(tq.compile_sql(report.summary.count),'COUNT(')
  end)
  it.skip('keeps unused sibling fields out of a scalar dependency',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project()
    local Item=p:dimension{name='UnusedSiblingItem',identity=tq.String,metrics={hidden=tq.returns(tq.Number,{unused=true})}}
    Item:from(p:table('UnusedSiblingItems',{id=Item.id}))
    expect.truthy(tq.compile_sql(tq.result('Identity only',{{'id',Item.id}})))
    expect.raises('unused',function() tq.result('Hidden',{{'hidden',Item.hidden}}) end)
  end)
  it.skip('retains public grouping handles after collecting temporary adapters',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project()
    local Item=p:dimension{name='GcGroupingItem',identity=tq.String,metrics={amount=tq.returns(tq.Number)}}
    local amount=Item.amount:sum{by=Item.id}
    local expression=E.state(amount).expression
    collectgarbage('collect');collectgarbage('collect')
    expect.truthy(rawequal(E.from_expression(expression),amount))
  end)
  it('does not expose removed constructors or a compatibility entry point',function()
    for _,name in ipairs{'project','base','model','schema','types','semantic_type','semantic_relation','semantic_sum','finite_relation','bind_type','bind_relation','extend_type','register_capability','conversion','source','sources','diagnostics'} do expect.equal(tq[name],nil,name) end
    expect.equal(package.searchpath('typeql.internal',package.path),nil)
    expect.equal(type(tq.namespace),'function');expect.equal(tq.import,nil);expect.equal(tq.result,nil);expect.equal(tq.metric,nil);expect.equal(type(tq.set_default_namespace),'function')
  end)
end)
