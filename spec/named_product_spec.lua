local expect=require('spec.support')
local tq=require('typeql')
local symbolic=require('typeql.dimensions.core')
local projection_ns=tq.namespace('OwnedProjectionValues')
tq.use(projection_ns)
tq.use("LogicalProductMethods")
tq.use('JoinRoleInputs')

describe('Named Cartesian products',function()
  it('rejects structural product fields that were never declared',function()
    local ns=tq.namespace('LogicalDimensionProducts')
    ns.A=tq.dimension()
    ns.B=tq.dimension()
    local record=tq.product{buyer=ns.A,seller=ns.A,details=tq.product{flag=tq.Bool,text=tq.String}}
    expect.raises_exact('no metric absent',function() return record.absent end)
  end)
  it('projects named and positional tuple components',function()
    local ns=projection_ns
    ns.Item=tq.dimension()
    ns.Item:with_namespace(ns):declare('raw',tq.Number)
    ns.Item:with_namespace(ns).payload=tq.tuple{buyer=ns.Item.raw,seller=ns.Item.raw+1,
      nested=tq.tuple{amount=ns.Item.raw,flag=false}}
    ns.Item:with_namespace(ns).paired=tq.tuple(ns.Item.raw,ns.Item.raw+2)
    expect.raises_exact('no metric unknown',function()
      local payload=ns.Item.payload
      return (payload.buyer+payload.seller+payload.nested.amount):image().unknown
    end)
    expect.raises_exact('no metric unknown',function()
      local positions=ns.Item.paired:image{'first','second'}
      return (positions.first+positions.second):image().unknown
    end)
    expect.raises_exact('no metric left',function() return ns.Item.payload.left end)
  end)
  it('publishes named record shapes',function()
    local ns=tq.namespace('ProductExport')
    ns:with_fields_in(ns).PromoRecord=tq.product{code=tq.String,time=tq.Time}
    local named=ns.PromoRecord
    expect.truthy(symbolic.sets.is(named))
  end)
  it('validates named product field syntax',function()
    expect.raises_exact('named product expects at least two fields',function() tq.product{amount=tq.Number} end)
    expect.raises_exact('product fields must be dimensions',function() tq.product{amount=1,currency=tq.String} end)
    expect.raises_exact('named product field name must be an identifier',function() tq.product{['a,b']=tq.Number,c=tq.String} end)
  end)

  it('projects arbitrary arity and nested fields through an explicit decoder',function()
    local ns=tq.file_namespace('product_recovery')
    ns.Row=tq.dimension()
    ns.Storage=tq.dimension()
    local Row=ns.Row:with_namespace(ns)
    local Stored=ns.Storage:with_namespace(ns)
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
      local raw=read:with_namespace(source.columns)
      local out=read:with_namespace(tq.file_namespace('decoded_product'))
      out.id=raw.id
      out.payload=tq.tuple{enabled=raw.enabled,label=raw.label,price=tq.tuple{amount=raw.amount,currency=raw.currency}}
      out.optional=raw.optional_currency:is_not():choose(tq.tuple{amount=raw.amount,currency=raw.optional_currency:coalesce('usd')},nil)
      return out
    end,{identity='id'})
    local out=Row:with_namespace(tq.file_namespace('display_product'))
    out.amount=Row.payload.price.amount*2
    out.optional_amount=Row.optional.amount
    out.enabled=Row.payload.enabled
    out.label=Row.payload.label
    expect.raises_exact('no metric left',function() return Row.payload.left end)
  end)

  it('disambiguates same-type roles in named cross joins',function()
    local ns=tq.namespace('JoinRoleInputs')
    ns.User=tq.dimension()
    ns.Flag=tq.dimension()
    local User=ns.User:with_namespace(ns)
    local Flag=ns.Flag:with_namespace(ns)
    User:declare('id',tq.String,{inverse=true})
    User:declare('email',tq.String)
    Flag:declare('id',tq.Bool,{inverse=true})
    local saved=require('spec.saved_support')
    saved.bind(User,{'id','email'},'join_users')
    saved.bind(Flag,{'id'},'join_flags',{{id=false},{id=true}})
    local grid=tq.product{buyer=ns.User,seller=ns.User,enabled=ns.Flag}
    local Buyer,Seller=grid.buyer,grid.seller
    ns:with_fields_in(tq.file_namespace("join_projections")).Grid=grid
    local out=ns.Grid:with_namespace(tq.file_namespace("joined_roles"))
    out.buyer_email=Buyer.email
    out.seller_email=Seller.email
    out.enabled_value=grid.enabled.id
    expect.raises_exact('metric email is not applicable to receiver domain',function() return grid.email end)
    expect.raises_exact('product components must have the same source',function() return tq.tuple{user=User.id,flag=Flag.id} end)
  end)
end)
