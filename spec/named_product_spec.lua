local expect=require('spec.native_support')
local tq=require('typeql')
local D=require('typeql.dimensions.core')
local S=D.sets

describe('Named Cartesian products',function()
  it('names record shapes without changing their structural identity',function()
    local shape=tq.product{code=tq.String,time=tq.Time}
    local named=tq.product({code=tq.String,time=tq.Time},{name='PromoRecord'})
    expect.truthy(S.equal(shape,named))
    expect.equal(S.name(named),'PromoRecord')
  end)
  it('canonicalizes fields and includes names in type identity and set operations',function()
    local money=tq.product{amount=tq.Number,currency=tq.String}
    local reordered=tq.product{{'currency',tq.String},{'amount',tq.Number}}
    expect.equal(money,reordered)
    expect.truthy(S.disjoint(money,tq.product{count=tq.Number,currency=tq.String}))
    expect.truthy(S.disjoint(money,tq.Number*tq.String))
    local partial=tq.product{amount=tq.Number|tq.Null,currency=tq.String}
    expect.truthy(money:is_subset(partial))
    expect.falsy(partial:is_subset(money))
    expect.truthy(S.equal(partial & ~money,tq.product{amount=tq.Null,currency=tq.String}))
    expect.truthy(tq.contains(money,{amount=0,currency='usd'}))
    expect.falsy(tq.contains(money,{0,'usd'}))
    expect.falsy(tq.contains(money,{amount=0,currency='usd',extra=true}))
    expect.raises('at least two',function() tq.product{amount=tq.Number} end)
    expect.raises('duplicate',function() tq.product{{'a',tq.Number},{'a',tq.String}} end)
    expect.raises('dimensions',function() tq.product{amount=1,currency=tq.String} end)
    expect.raises('identifier',function() tq.product{['a,b']=tq.Number,c=tq.String} end)
  end)

  it('projects arbitrary arity and nested fields through physical recovery and nullable unions',function()
    local p=tq.project()
    local price=tq.product{amount=tq.Number,currency=tq.String}
    local record=tq.product{active=tq.Bool,id=tq.String,price=price}
    local A=p:dimension{name='NamedRows',metrics={payload=tq.returns(record),optional=tq.returns(price|tq.Null)}}
    local storage=p:table('NamedRows',{active=A.payload.active,id=A.payload.id,
      amount=A.payload.price.amount,currency=A.payload.price.currency,
      optional_amount=A.optional.amount,optional_currency=A.optional.currency})
    A:from(storage)
    expect.equal(tq.type_of(A.payload.price.amount),tq.Number)
    expect.truthy(S.equal(tq.type_of(A.optional.amount),tq.Number|tq.Null))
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

  it('projects inherited metrics and disambiguates same-type roles in named cross joins',function()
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
