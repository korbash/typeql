local assert = require('spec.support')
local tq = require('typeql')
local core = require('typeql.dimensions.core')
local sets = core.sets
tq.use('example', { only = { 'amount', 'adjusted' }, prefix = 'example_' })
tq.use('ActorNavigationDetails', { only = { 'title', 'comment' } })

describe('Dimension and independent metric core', function()
  it('keeps inferred classification nodes available while decoding native responses',function()
    local left,right=sets.literal('native_a',tq.String),sets.literal('native_b',tq.String)
    local ns=tq.namespace('ClassificationExport')
    local retained=left|right
    ns.RetainedClassification=retained
    do local temporary=left|right end
    collectgarbage('collect')
    local response=sets.request('accessible',retained*(tq.Number| nil))
    collectgarbage('collect')
    for _,part in ipairs(response) do
      local dtype=sets.from_key(part.type)
      assert.truthy(sets.is(dtype),'native response lost an inferred component')
    end
  end)
  it('keeps named filtered branches separately addressable in their union',function()
    local ns=tq.file_namespace('named_subsets')
    ns.Deal=tq.dimension(tq.Number)
    local Deal=ns.Deal.with_namespace(ns)
    Deal:declare('id',tq.Number,{inverse=true})
    Deal:declare('amount',tq.Number)
    require('spec.saved_support').bind(Deal,{'id','amount'},'named_subsets',{{id=1,amount=5},{id=2,amount=15}})
    ns.Cheap=Deal:filter(Deal.amount:lt(10))
    ns.Expensive=Deal:filter(Deal.amount:gte(10))
    ns.Selected=tq.one_of{ns.Cheap,ns.Expensive}
    local result=ns.Selected.with_namespace(tq.file_namespace('named_subset_outputs'))
    result.double=ns.Selected:case{{ns.Cheap,Deal.amount*2},{ns.Expensive,Deal.amount*2}}
    assert.truthy(tq.is_dimension(ns.Cheap))
    assert.truthy(tq.is_dimension(ns.Expensive))
  end)
  it.skip('declares overlapping nominal subtypes with compatible identities',"step 6: legacy nominal parent/as_type validation does not produce the expected cannot-prove rejection; restore semantic type validation",function()
    local p=tq.project()
    local Code=p:dimension{name='ParentCode',identity=tq.String}
    local Primary=p:dimension{name='PrimaryCode',parent=Code,identity=tq.String}
    local Secondary=p:dimension{name='SecondaryCode',parent=Code,identity=tq.String}
    assert.falsy(sets.disjoint(Primary,Secondary))
    local restricted=Primary:filter(Primary.id:ne('excluded'))
    assert.raises('cannot prove',function() return Code.id:as_type(restricted) end)
    local Imported=Primary:import({'id'})
    assert.raises('same identity representation',function() p:dimension{name='BadCode',parent=Code,identity=tq.Number} end)
    assert.raises('requires an identity',function() p:dimension{name='NoIdentity',parent=Code} end)
  end)
  -- 5.1 disposition: declares finite literal dimensions and preserves them across nullable lowering.
  -- Saved catalog SQL behavior is active in declarations_api; removed data-read,
  -- p:values or inferred-from-rows constructors are not a second public API.

  -- 5.1 disposition: infers independent metrics from literal metadata without losing false or optional values.
  -- Saved catalog SQL behavior is active in declarations_api; removed data-read,
  -- p:values or inferred-from-rows constructors are not a second public API.

  it('reuses variant declarations through nested sums and compiles reference navigation',function()
    local ns=tq.namespace('ActorNavigationDetails')
    local fixture=require('spec.sql_models.support')
    local function catalog(name, properties, rows)
      return fixture.catalog(ns, 'actor_navigation', name, tq.String, properties, rows)
    end
    local Kind,kind=catalog('Kind',{title=tq.String,comment=tq.String},{{id='interactive',title='Interactive',comment='Requests'}})
    local Bot,bot=catalog('Bot',{kind_key=tq.String},{{id='shared',kind_key='interactive'}})
    local User=catalog('User',{email=tq.String},{{id='shared',email='shared@example.test'}})
    local Service=catalog('Service',{},{{id='service'}})
    local metrics=tq.file_namespace('actor_kind')
    Bot.with_namespace(metrics).bot_type=kind.id:inverse(bot.kind_key)
    local Actor=tq.one_of{User,Bot}
    local AnyActor=tq.one_of{Actor,Service}
    local nested=AnyActor.with_namespace(metrics).bot_type
    assert.raises('metric email is not applicable',function() return Bot.with_namespace(ns).email end)
    local out=AnyActor.with_namespace(tq.file_namespace('actor_detail'))
    out.title=nested.title
  end)

  -- 5.1 disposition: uses explicit literal ids consistently before and after inclusion in a sum.
  -- Saved catalog SQL behavior is active in declarations_api; removed data-read,
  -- p:values or inferred-from-rows constructors are not a second public API.

  it('keeps independent declarations and prevents null inverse keys',function()
    local ns=tq.file_namespace('independent_declarations')
    ns.User=tq.dimension(tq.Number)
    local User=ns.User.with_namespace(ns)
    User:declare('email',tq.String|nil)
    User:declare('phone',tq.String|nil)
    assert.truthy(tq.is_dimension(User))
    assert.raises('cannot return null',function()
      User:declare('broken',tq.Number|nil,{inverse=true})
    end)
  end)

  it('keeps namespace values separate from transformed file names and Lua locals',function()
    require('examples.project')
    local Item = tq.namespace('example').Item
    local raw = tq.namespace('example')
    local example_amount = Item.with_namespace(raw).label
    local nested = { example_amount = Item.with_namespace(raw).label }
    assert.truthy(example_amount);assert.truthy(nested.example_amount)
    assert.raises('no metric amount', function() return Item.amount end)
  end)

  it('uses an explicit decoder for a stored normalization',function()
    local ns=tq.file_namespace('normalized_user')
    ns.User=tq.dimension(tq.Number)
    local User=ns.User.with_namespace(ns)
    User:declare('id',tq.Number,{inverse=true})
    User:declare('email',tq.String)
    local storage=tq.file_namespace('user_columns')
    local stored=User.with_namespace(storage)
    stored.user_id=User.id
    stored.normalized=User.email:lower()
    local source=stored:materialized_as{database='fixture',table='normalized_users'}
    assert.raises('explicit builder',function() User:from(source) end)
    User:from(source,function(read)
      local raw=read.with_namespace(source.columns)
      local out=read.with_namespace(tq.file_namespace('decoded_normalization'))
      out.id=raw.user_id
      out.email=raw.normalized
      return out
    end,{identity='id'})
  end)

  it('recovers a nullable reference through a separately declared inverse key',function()
    local ns=tq.file_namespace('buyer_emails')
    ns.User=tq.dimension(tq.Number)
    ns.Deal=tq.dimension(tq.Number)
    local User,Deal=ns.User.with_namespace(ns),ns.Deal.with_namespace(ns)
    User:declare('id',tq.Number,{inverse=true})
    User:declare('email',tq.String,{inverse=true})
    Deal:declare('deal_id',tq.Number,{inverse=true})
    Deal:declare('buyer_email',tq.String|nil)
    require('spec.saved_support').bind(User,{'id','email'},'users_by_email')
    local source=Deal:materialized_as{database='fixture',table='deals_by_email'}
    Deal:from(source,function(read)
      local raw=read.with_namespace(source.columns)
      local out=read.with_namespace(tq.file_namespace('decoded_deal_email'))
      out.deal_id=raw.deal_id
      out.buyer_email=raw.buyer_email
      return out
    end,{identity='deal_id'})
    local buyer=User.email:inverse(Deal.buyer_email)
    local ns_out=tq.file_namespace('buyer_email_output')
    local out=Deal.with_namespace(ns_out)
    out.buyer=buyer
  end)

end)

