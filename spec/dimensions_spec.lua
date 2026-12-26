local assert = require('spec.support')
local tq = require('typeql')
local symbolic=require('typeql.dimensions.core')
tq.use('example', { only = { 'amount', 'adjusted' }, prefix = 'example_' })
tq.use('ActorNavigationDetails', { only = { 'title', 'comment' } })

describe('Dimension and independent metric core', function()
  it('keeps named filtered branches separately addressable in their union',function()
    local ns=tq.file_namespace('named_subsets')
    ns.Deal=tq.dimension{key = tq.Number}
    local Deal=ns.Deal:with_namespace(ns)
    Deal.identifier = Deal.id.key[1]
    Deal:declare('amount',tq.Number)
    require('spec.saved_support').bind(ns.Deal,Deal,{'id','amount'},'named_subsets',{{id=1,amount=5},{id=2,amount=15}})
    ns.Cheap=Deal:filter(Deal.amount:lt(10))
    ns.Expensive=Deal:filter(Deal.amount:gte(10))
    ns.Selected=tq.one_of{ns.Cheap,ns.Expensive}
    local result=ns.Selected:with_namespace(tq.file_namespace('named_subset_outputs'))
    result.double=ns.Selected:case{{ns.Selected:is(ns.Cheap),Deal.amount*2},{ns.Selected:is(ns.Expensive),Deal.amount*2}}
    assert.truthy(symbolic.sets.is(ns.Cheap))
    assert.truthy(symbolic.sets.is(ns.Expensive))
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
    Bot:with_namespace(metrics).bot_type=kind.id.key[1]:inverse(bot.kind_key)
    local Actor=tq.one_of{User,Bot}
    local AnyActor=tq.one_of{Actor,Service}
    local nested=AnyActor:with_namespace(metrics).bot_type
    assert.raises_exact('metric email is not applicable to receiver domain',function() return Bot:with_namespace(ns).email end)
    AnyActor.title=nested.title
    ns:with_fields_in(tq.file_namespace('actor_detail')).AnyActor=AnyActor
  end)

  -- 5.1 disposition: uses explicit literal ids consistently before and after inclusion in a sum.
  -- Saved catalog SQL behavior is active in declarations_api; removed data-read,
  -- p:values or inferred-from-rows constructors are not a second public API.

  it('keeps independent declarations and prevents null inverse keys',function()
    local ns=tq.file_namespace('independent_declarations')
    ns.User=tq.dimension{key = tq.Integer}
    local User=ns.User:with_namespace(ns)
    User:declare('email',tq.String|nil)
    User:declare('phone',tq.String|nil)
    assert.truthy(symbolic.sets.is(User))
    assert.raises_exact('invertible metric cannot return null on its domain',function()
      User:declare('broken',tq.Number|nil,{inverse=true})
    end)
  end)

  it('keeps namespace values separate from transformed file names and Lua locals',function()
    require('examples.project')
    local Item = tq.namespace('example').Item
    local raw = tq.namespace('example')
    local example_amount = Item:with_namespace(raw).label
    local nested = { example_amount = Item:with_namespace(raw).label }
    assert.truthy(example_amount);assert.truthy(nested.example_amount)
    assert.raises_exact('no metric amount', function() return Item.amount end)
  end)

  it('uses an explicit inverse for a stored normalization',function()
    local ns=tq.file_namespace('normalized_user')
    ns.User=tq.dimension{key = tq.Number}
    local User=ns.User:with_namespace(ns)
    User.identifier = User.id.key[1]
    User:declare('email',tq.String)
    -- Without the inverse the rebuild reports
    -- "User.email: колонка NORMALIZED хранит lower(email); у lower нет обратной,
    -- задайте :with_inverse"; recovery diagnostics are not raised in Lua.
    local tables=tq.file_namespace('normalized_tables')
    local stored=ns.User:materialized_as{database='fixture',table='normalized_users'}
    stored.USER_ID=User.id.key[1]
    stored.NORMALIZED=User.email:lower():with_inverse(function(v) return v end)
    tables.STORED=stored
    User:require_storage{from = {tables.STORED}}
  end)

  it('inverts a complete tuple of image projections',function()
    local names=tq.file_namespace('image_projection_inverse')
    names.Event=tq.dimension{key = tq.Integer}
    local Event=names.Event:with_namespace(names)
    Event:declare('project_id',tq.String)
    Event:declare('token',tq.String|nil)
    Event:declare('other_token',tq.String|nil)
    local key=tq.tuple(Event.project_id,Event.token)
    names:with_fields_in(names).Result=key:image{'project','token'}
    local Result=names.Result:with_namespace(names)
    Result.identifier=tq.tuple{project=Result.project,token=Result.token}
    local target=tq.tuple{project=Event.project_id,token=Event.token}
    local out=Event:with_namespace(tq.file_namespace('image_projection_outputs'))
    out.exists=Result.identifier:inverse(target):is_not()
    Event.device=Result.identifier:inverse(target)
    out.project=Event.device:with_namespace(names).project
    assert.raises_exact('inverse receiver is incompatible with the lookup key',function()
      return Result.identifier:inverse(Event.project_id)
    end)
    Result.incomplete=tq.tuple{a=Result.project,b=Result.project}
    assert.raises_exact('metric is not invertible',function()
      return Result.incomplete:inverse(tq.tuple{a=Event.project_id,b=Event.project_id})
    end)
    names:with_fields_in(names).Other=tq.tuple(Event.project_id,Event.other_token):image{'other_project','other_token'}
    local Other=names.Other:with_namespace(names)
    assert.raises_exact('product components must have the same source',function()
      return tq.tuple{project=Result.project,token=Other.other_token}
    end)
  end)

  it('recovers a nullable reference through a separately declared inverse key',function()
    local ns=tq.file_namespace('buyer_emails')
    ns.User=tq.dimension{key = tq.Number}
    ns.Deal=tq.dimension{key = tq.Number}
    local User,Deal=ns.User:with_namespace(ns),ns.Deal:with_namespace(ns)
    User.identifier = User.id.key[1]
    User:declare('email',tq.String,{inverse=true})
    Deal.deal_id = Deal.id.key[1]
    Deal:declare('buyer_email',tq.String|nil)
    require('spec.saved_support').bind(ns.User,User,{'id','email'},'users_by_email')
    require('spec.saved_support').bind(ns.Deal,Deal,{'deal_id','buyer_email'},'deals_by_email')
    local buyer=User.email:inverse(Deal.buyer_email)
    local ns_out=tq.file_namespace('buyer_email_output')
    local out=Deal:with_namespace(ns_out)
    out.buyer=buyer
  end)

end)

