local expect=require('spec.native_support')
local tq=require('typeql')
local D=require('typeql.dimensions.core')
local S=D.sets
local projection_ns=tq.namespace('OwnedProjectionValues')
tq.use(projection_ns)
tq.use("LogicalProductMethods")
tq.use('JoinRoleInputs')

describe('Named Cartesian products',function()
  it('rejects structural product fields that were never declared',function()
    local ns=tq.namespace('LogicalDimensionProducts')
    ns.A=tq.dimension(tq.Number)
    ns.B=tq.dimension(tq.String)
    local record=tq.product{buyer=ns.A,seller=ns.A,details=tq.product{flag=tq.Bool,text=tq.String}}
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
    expect.raises('no metric',function() return ns.Item.payload.left end)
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
    expect.raises('no metric',function() return Row.payload.left end)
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
    expect.raises('not applicable',function() return grid.email end)
    expect.raises('same source',function() return tq.tuple{user=User.id,flag=Flag.id} end)
  end)
end)
