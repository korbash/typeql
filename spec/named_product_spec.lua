local expect=require('spec.native_support')
local tq=require('typeql')
local D=require('typeql.dimensions.core')
local S=D.sets
local projection_ns=tq.namespace('OwnedProjectionValues')
tq.use(projection_ns)
tq.use("LogicalProductMethods")
tq.use('JoinRoleInputs')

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
  it('reads equal product field types and retains their builtin declaration',function()
    local ns=tq.namespace('CanonicalShapeTypes')
    ns.Point=tq.dimension(tq.Number)
    ns.Point.with_namespace(ns):declare('at',tq.Time)
    local hour_definition=S.state(tq.Hour).definition
    expect.truthy(rawequal(tq.type_of(ns.Point.with_namespace(ns).at:to_hour()),tq.Hour))
    expect.truthy(rawequal(S.canonical(tq.Hour),tq.Hour))
    expect.equal(S.state(tq.Hour).definition,hour_definition)
    local product=tq.product{left=tq.String,right=tq.String,stamp=tq.Hour}
    expect.truthy(S.equal(tq.type_of(product.left),tq.String))
    expect.truthy(S.equal(tq.type_of(product.right),tq.String))
    expect.truthy(S.equal(tq.type_of(product.stamp),tq.Hour))
    expect.truthy(rawequal(S.canonical(tq.String),tq.String))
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

  it('projects arbitrary arity and nested fields through an explicit decoder',function()
    local ns=tq.file_namespace('product_recovery')
    ns.Row=tq.dimension(tq.Number)
    ns.Storage=tq.dimension(tq.Number)
    local Row=ns.Row.with_namespace(ns)
    local Stored=ns.Storage.with_namespace(ns)
    local price=tq.product{amount=tq.Number,currency=tq.String}
    local record=tq.product{enabled=tq.Bool,label=tq.String,price=price}
    Row:declare('id',tq.Number,{inverse=true})
    Row:declare('payload',record)
    Row:declare('optional',price|nil)
    Stored:declare('id',tq.Number,{inverse=true})
    Stored:declare('enabled',tq.Bool)
    Stored:declare('label',tq.String)
    Stored:declare('amount',tq.Number)
    Stored:declare('currency',tq.String)
    Stored:declare('optional_currency',tq.String|nil)
    local source=Stored:materialized_as{database='fixture',table='flat_products'}
    Row:from(source,function(read)
      local raw=read.with_namespace(source.columns)
      local out=read.with_namespace(tq.file_namespace('decoded_product'))
      out.id=raw.id
      out.payload=tq.tuple{enabled=raw.enabled,label=raw.label,price=tq.tuple{amount=raw.amount,currency=raw.currency}}
      out.optional=raw.optional_currency:is_not():choose(tq.tuple{amount=raw.amount,currency=raw.optional_currency:coalesce('usd')},nil)
      return out
    end,{identity='id'})
    local out=Row.with_namespace(tq.file_namespace('display_product'))
    out.amount=Row.payload.price.amount*2
    out.optional_amount=Row.optional.amount
    out.enabled=Row.payload.enabled
    out.label=Row.payload.label
    expect.equal(tq.type_of(Row.payload),record)
    expect.equal(tq.type_of(out.amount),tq.Number)
    expect.equal(tq.type_of(out.optional_amount),tq.Number|nil)
    expect.raises('no metric',function() return Row.payload.left end)
    local sql=tq.compile_sql(out)
    expect.contains(sql,'ARRAY_CONSTRUCT(')
    expect.contains(sql,'"OPTIONAL_CURRENCY"')
    expect.contains(sql,'"flat_products"')
  end)

  it('disambiguates same-type roles in named cross joins',function()
    local ns=tq.namespace('JoinRoleInputs')
    ns.User=tq.dimension(tq.String)
    ns.Flag=tq.dimension(tq.Bool)
    local User=ns.User.with_namespace(ns)
    local Flag=ns.Flag.with_namespace(ns)
    User:declare('id',tq.String,{inverse=true})
    User:declare('email',tq.String)
    Flag:declare('id',tq.Bool,{inverse=true})
    local saved=require('spec.saved_support')
    saved.bind(User,{'id','email'},'join_users')
    saved.bind(Flag,{'id'},'join_flags',{{id=false},{id=true}})
    local grid=tq.product{buyer=ns.User,seller=ns.User,enabled=ns.Flag}
    local Buyer,Seller=grid.buyer,grid.seller
    local out=grid.with_namespace(tq.file_namespace('joined_roles'))
    out.buyer_email=Buyer.email
    out.seller_email=Seller.email
    out.enabled_value=grid.enabled.id
    expect.equal(tq.type_of(Buyer),ns.User)
    expect.equal(tq.type_of(Seller),ns.User)
    expect.equal(tq.type_of(grid.enabled),ns.Flag)
    expect.equal(tq.type_of(out.buyer_email),tq.String)
    expect.equal(tq.type_of(out.seller_email),tq.String)
    expect.raises('not applicable',function() return grid.email end)
    local collision=tq.product{email=ns.User,enabled=ns.Flag}
    expect.equal(tq.type_of(collision.email),ns.User)
    expect.raises('same source',function() return tq.tuple{user=User.id,flag=Flag.id} end)
    local compiled=tq.compile(out)
    expect.contains(compiled.sql,'CROSS JOIN')
    expect.contains(compiled.sql,'AS "buyer_email"')
    expect.contains(compiled.sql,'AS "seller_email"')
  end)
end)
