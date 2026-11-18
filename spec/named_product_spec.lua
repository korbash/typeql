local expect=require('spec.native_support')
local tq=require('typeql')
local D=require('typeql.dimensions.core')
local S=D.sets
local projection_ns=tq.namespace('OwnedProjectionValues')
tq.use(projection_ns)
tq.use("LogicalProductMethods")

describe('Named Cartesian products',function()
  it('projects logical dimension products without physical bindings',function()
    local ns=tq.namespace('LogicalDimensionProducts')
    ns.A=tq.dimension(tq.Number)
    ns.B=tq.dimension(tq.String)
    local named=tq.namespace("LogicalProductMethods")
    ns.A.with_namespace(named):declare('is_null',tq.String)
    expect.truthy(S.equal(tq.type_of((ns.A*tq.Number).left.is_null),tq.String))
    local same=ns.A*ns.A
    expect.truthy(S.equal(tq.type_of(same.left),ns.A))
    expect.truthy(S.equal(tq.type_of(same.right),ns.A))
    local nested=(ns.A*ns.B)*ns.A
    expect.truthy(S.equal(tq.type_of(nested.left.right),ns.B))
    local record=tq.product{buyer=ns.A,seller=ns.A,details=tq.product{flag=tq.Bool,text=tq.String}}
    expect.truthy(S.equal(tq.type_of(record.buyer),ns.A))
    expect.truthy(S.equal(tq.type_of(record.details.flag:not_()),tq.Bool))
    expect.truthy(S.equal(tq.type_of((tq.Number*tq.String).left:floor()),tq.Integer))
    expect.raises('no explicitly selected physical implementation',function() return tq.compile_sql(record.buyer) end)
    expect.truthy(S.equal(tq.type_of(record.seller),ns.A))
    expect.truthy(S.equal(tq.type_of(record.details.flag),tq.Bool))
    local static=tq.product{flag=tq.Bool,missing=tq.type_of(nil)}
    expect.truthy(S.equal(tq.type_of(static.flag),tq.Bool))
    expect.truthy(S.equal(tq.type_of(static.missing),tq.type_of(nil)))
    expect.raises('no metric',function() return record.absent end)
  end)
  it('projects owned public tuple and pair values through selected nullable metrics',function()
    local ns=projection_ns
    ns.Item=tq.dimension(tq.Number)
    ns.Other=tq.dimension(tq.Number)
    ns.Item.with_namespace(ns):declare('raw',tq.Number)
    ns.Other.with_namespace(ns):declare('optional',ns.Item| nil)
    ns.Item.with_namespace(ns).payload=tq.tuple{buyer=ns.Item.raw,seller=ns.Item.raw+1,
      nested=tq.tuple{amount=ns.Item.raw,flag=false}}
    ns.Item.with_namespace(ns).paired=tq.pair(ns.Item.raw,ns.Item.raw+2)
    expect.truthy(S.equal(tq.type_of(ns.Item.payload.buyer),tq.Number))
    expect.truthy(S.equal(tq.type_of(ns.Item.payload.seller),tq.Number))
    expect.truthy(S.equal(tq.type_of(ns.Item.payload.nested.amount),tq.Number))
    expect.truthy(S.equal(tq.type_of(ns.Item.paired.left),tq.Number))
    expect.truthy(S.equal(tq.type_of(ns.Other.optional.paired.right),tq.Number| nil))
    expect.raises('no metric',function() return ns.Item.payload.left end)
  end)
  it('keeps each same-type field alias and origin in the saved native shape',function()
    -- Materializing an owned metric returns an anonymous type facade. It must
    -- not replace the canonical builtin used by later saved product shapes.
    local ns=tq.namespace('CanonicalShapeTypes')
    ns.Point=tq.dimension(tq.Number)
    ns.Point.with_namespace(ns):declare('at',tq.Time)
    local hour_definition=S.state(tq.Hour).definition
    expect.truthy(rawequal(tq.type_of(ns.Point.with_namespace(ns).at:to_hour()),tq.Hour))
    expect.truthy(rawequal(S.canonical(tq.Hour),tq.Hour))
    expect.equal(S.state(tq.Hour).definition,hour_definition)
    local N=require('typeql.native')
    local definitions=require('typeql.runtime.definitions')
    local declarations=require('typeql.runtime.declarations')
    local left=S.alias(tq.String,'LeftCode',{path='left-code.lua',line=3})
    local right=S.alias(tq.String,'RightCode',{path='right-code.lua',line=9})
    local product=tq.product{left=left,right=right}
    local id=declarations.type_facade(product)
    local saved=N.request{operation='storage',method='definition_get',id=id}
    local first=N.request{operation='storage',method='definition_get',id=saved.shape.fields[1].dtype}
    local second=N.request{operation='storage',method='definition_get',id=saved.shape.fields[2].dtype}
    expect.equal(first.name,'LeftCode');expect.equal(second.name,'RightCode')
    expect.equal(first.definition.path,'left-code.lua');expect.equal(second.definition.path,'right-code.lua')
    expect.equal(first.cell,second.cell)
    expect.truthy(saved.shape.fields[1].dtype~=saved.shape.fields[2].dtype)
    local again=N.request{operation='module_graph',method='type_facade',key=saved.key,names={[saved.key]={name=saved.name,named=false}}}
    expect.equal(again,id)
    local rebuilt=N.request{operation='storage',method='definition_get',id=again}
    for i=1,2 do expect.equal(rebuilt.shape.fields[i].dtype,saved.shape.fields[i].dtype) end
    local nested=declarations.type_facade(tq.product{codes=product,stamp=tq.Hour})
    definitions.begin_request()
    local restored=S.state(definitions.get(nested)).fields
    local codes=S.state(restored[1].type).fields
    expect.equal(S.name(codes[1].type),'LeftCode')
    expect.equal(S.name(codes[2].type),'RightCode')
    expect.equal(S.state(codes[1].type).definition.path,'left-code.lua')
    expect.equal(S.state(codes[2].type).definition.path,'right-code.lua')
    expect.falsy(rawequal(codes[1].type,codes[2].type))
    expect.falsy(rawequal(codes[1].type,tq.String))
    expect.truthy(rawequal(S.canonical(tq.String),tq.String))
    expect.truthy(rawequal(restored[2].type,tq.Hour))
  end)
  it('names record shapes without changing their structural identity',function()
    local shape=tq.product{code=tq.String,time=tq.Time}
    local ns=tq.namespace('ProductExport')
    ns.PromoRecord=tq.product{code=tq.String,time=tq.Time}
    local named=ns.PromoRecord
    expect.truthy(S.equal(shape,named))
    expect.equal(require('typeql.namespaces').semantic_id(named),require('typeql.namespaces').semantic_id(shape))
  end)
  it('canonicalizes fields and includes names in type identity and set operations',function()
    local money=tq.product{amount=tq.Number,currency=tq.String}
    local reordered=tq.product{{'currency',tq.String},{'amount',tq.Number}}
    expect.equal(money,reordered)
    expect.truthy(S.disjoint(money,tq.product{count=tq.Number,currency=tq.String}))
    expect.truthy(S.disjoint(money,tq.Number*tq.String))
    local partial=tq.product{amount=tq.Number| nil,currency=tq.String}
    expect.truthy(money:is_subset(partial))
    expect.falsy(partial:is_subset(money))
    expect.truthy(S.equal(partial & ~money,tq.product{amount=tq.type_of(nil),currency=tq.String}))
    expect.truthy(require('typeql.dimensions.core').check_literal(money,{amount=0,currency='usd'}))
    expect.falsy(require('typeql.dimensions.core').check_literal(money,{0,'usd'}))
    expect.falsy(require('typeql.dimensions.core').check_literal(money,{amount=0,currency='usd',extra=true}))
    expect.raises('at least two',function() tq.product{amount=tq.Number} end)
    expect.raises('duplicate',function() tq.product{{'a',tq.Number},{'a',tq.String}} end)
    expect.raises('dimensions',function() tq.product{amount=1,currency=tq.String} end)
    expect.raises('identifier',function() tq.product{['a,b']=tq.Number,c=tq.String} end)
  end)

  it.skip('projects arbitrary arity and nested fields through physical recovery and nullable unions',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project()
    local price=tq.product{amount=tq.Number,currency=tq.String}
    local record=tq.product{active=tq.Bool,id=tq.String,price=price}
    local A=p:dimension{name='NamedRows',metrics={payload=tq.returns(record),optional=tq.returns(price| nil)}}
    local storage=p:table('NamedRows',{active=A.payload.active,id=A.payload.id,
      amount=A.payload.price.amount,currency=A.payload.price.currency,
      optional_amount=A.optional.amount,optional_currency=A.optional.currency})
    A:from(storage)
    expect.equal(tq.type_of(A.payload.price.amount),tq.Number)
    expect.truthy(S.equal(tq.type_of(A.optional.amount),tq.Number| nil))
    expect.raises('no metric',function() return A.payload.left end)
    local changed=A:assign{payload=tq.tuple{price=tq.tuple{currency=A.payload.price.currency,amount=A.payload.price.amount*2},
      id=A.payload.id,active=A.payload.active}}
    expect.equal(tq.type_of(changed.payload),record)
    expect.contains(tq.compile_sql(changed.payload.price.amount),'ARRAY_CONSTRUCT')
    local doc=require('typeql.inspection').describe(A.payload,{scope={values={}}})
    expect.truthy(doc.components.price)
    expect.equal(doc.types[1].fieldNames[3],'price')
    expect.equal(doc.structure.children[1].field,'active')
    expect.contains(doc.typeLabel,'price:')
    expect.contains(require('typeql.inspection').describe(changed.payload).formula.code,'amount = ')
    expect.contains(require('typeql.inspection').describe(A.payload.price.amount).formula.code,'.price.amount')
  end)

  it.skip('projects inherited metrics and disambiguates same-type roles in named cross joins',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project()
    local Users=p:dimension{name='NamedUsers',metrics={id=tq.returns(tq.String),email=tq.returns(tq.String)}}
    Users:from(p:table('NamedUsers',{id=Users.id,email=Users.email}))
    local Flags=p:values('NamedFlags',tq.Bool,{false,true})
    local grid=tq.product{buyer=Users,seller=Users,enabled=Flags}
    expect.equal(tq.type_of(grid.buyer.email),tq.String)
    expect.equal(tq.type_of(grid.seller.id),tq.String)
    expect.equal(tq.type_of(grid.enabled),tq.type_of(Flags))
    expect.raises('ambiguous metric email',function() return grid.email end)
    expect.contains(tq.compile_sql(tq.result('Roles',{{'buyer',grid.buyer.id},{'seller',grid.seller.id},{'flag',grid.enabled}})),'CROSS JOIN')
    local unique=tq.product{user=Users,enabled=Flags}
    expect.equal(tq.type_of(unique.email),tq.String)
    local entries={}
    for _,entry in ipairs(unique:interface().metrics) do entries[entry.name]=entry end
    expect.equal(entries.email.projection[1],'user')
    expect.truthy(entries.user)
    expect.falsy(entries.left)
    local collision=tq.product{email=Users,enabled=Flags}
    local count=0
    for _,entry in ipairs(collision:interface().metrics) do
      if entry.name=='email' then count=count+1;expect.equal(tq.type_of(entry.metric),Users) end
    end
    expect.equal(count,1)
    expect.raises('same source',function() tq.tuple{user=Users.id,flag=Flags.value} end)
  end)
end)
