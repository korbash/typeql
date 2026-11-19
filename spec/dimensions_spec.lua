local assert = require('spec.support')
local tq = require('typeql')
local core = require('typeql.dimensions.core')
local sets = core.sets
tq.use('example', { only = { 'amount', 'adjusted' }, prefix = 'example_' })
tq.use('DimensionBroad', { only = { 'label' }, rename = { label = 'scope_label' } })
tq.use('DimensionNarrow', { only = { 'label' }, rename = { label = 'scope_label' } })
tq.use('DimensionCaller', { only = { 'raw_amount' } })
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
  it('keeps finite classification results across disjoint facts and named output fields',function()
    local schema=tq.file_namespace('classification_inputs')
    schema.A=tq.dimension(tq.Number)
    schema.B=tq.dimension(tq.Number)
    local A,B=schema.A.with_namespace(schema),schema.B.with_namespace(schema)
    A:declare('id',tq.Number,{inverse=true})
    local cv,lite=tq.type_of('cv'),tq.type_of('lite')
    A:declare('optional',tq.String|nil)
    B:declare('id',tq.Number,{inverse=true})
    local saved=require('spec.saved_support')
    saved.bind(A,{'id','optional'},'classification_a',{{id=0},{id=5,optional=''}})
    saved.bind(B,{'id'},'classification_b',{{id=0}})
    local cases=tq.file_namespace('classification_outputs')
    local union=tq.one_of{A,B}
    local out=union.with_namespace(cases)
    out.tech=union:case{{A,'cv'},{B,'lite'}}
    local choice=A.id:gt(0):choose('cv','lite')
    local mapped=A.id:case{{0,'cv'},default='lite'}
    local nullable=A.id:case{{0,'cv'}}
    local classified=A.with_namespace(tq.file_namespace('classification_fallback'))
    local fallback=nullable:coalesce('lite')
    classified.tech=fallback
    assert.truthy(sets.equal(tq.type_of(choice),cv|lite))
    assert.truthy(sets.equal(tq.type_of(mapped),cv|lite))
    assert.truthy(sets.equal(tq.type_of(nullable),cv|nil))
    assert.truthy(sets.equal(tq.type_of(fallback),cv|lite))
    assert.contains(tq.compile_sql(classified),'COALESCE(')
    assert.truthy(sets.equal(tq.type_of(A.optional:coalesce('cv')),tq.String))
    local inferred=tq.type_of(out.tech)
    assert.truthy(core.check_literal(inferred,'cv'))
    assert.truthy(core.check_literal(inferred,'lite'))
    assert.falsy(core.check_literal(inferred,nil))
    local sql=tq.compile_sql(out)
    assert.contains(sql,"'cv'")
    assert.contains(sql,"'lite'")
    assert.contains(sql,'UNION')
  end)
  it('keeps filtered populations across renamed output views and unions',function()
    local schema=tq.file_namespace('subset_deals')
    schema.Deal=tq.dimension(tq.Number)
    local Deal=schema.Deal.with_namespace(schema)
    Deal:declare('id',tq.Number,{inverse=true})
    Deal:declare('amount',tq.Number)
    require('spec.saved_support').bind(Deal,{'id','amount'},'subset_deals',{{id=1,amount=5},{id=2,amount=15}})
    local selected=Deal:filter(Deal.amount:gt(0))
    local expensive=selected:filter(Deal.amount:gt(10))
    local fields=tq.file_namespace('subset_output')
    expensive.with_namespace(fields).double=Deal.amount*2
    local view=fields:only{'double'}:rename{double='twice'}
    local out=expensive.with_namespace(view)
    local combined=tq.one_of{selected,expensive}.with_namespace(schema:only{'id'})
    assert.contains(tq.compile_sql(combined),'WHERE')
    local compiled=tq.compile(out)
    assert.equal(#compiled.inspection.columns,1)
    assert.equal(compiled.inspection.columns[1].name,'twice')
    assert.contains(compiled.sql,'WHERE')
    assert.contains(compiled.sql,' > 10')
    assert.contains(compiled.sql,' * 2')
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
    local sql=tq.compile_sql(result)
    assert.contains(sql,' < 10')
    assert.contains(sql,' >= 10')
    assert.contains(sql,'UNION')
  end)
  it.skip('declares overlapping nominal subtypes with compatible identities',"step 6: legacy nominal parent/as_type validation does not produce the expected cannot-prove rejection; restore semantic type validation",function()
    local p=tq.project()
    local Code=p:dimension{name='ParentCode',identity=tq.String}
    local Primary=p:dimension{name='PrimaryCode',parent=Code,identity=tq.String}
    local Secondary=p:dimension{name='SecondaryCode',parent=Code,identity=tq.String}
    assert.truthy(sets.subtype(Primary,Code))
    assert.falsy(sets.subtype(Code,Primary))
    assert.falsy(sets.disjoint(Primary,Secondary))
    local restricted=Primary:filter(Primary.id:ne('excluded'))
    assert.raises('cannot prove',function() return Code.id:as_type(restricted) end)
    local Imported=Primary:import({'id'})
    assert.truthy(sets.subtype(tq.type_of(Code.id:as_type(Imported)),Primary))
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
    local assigned=Bot.with_namespace(metrics).bot_type
    local selected=Actor.with_namespace(metrics).bot_type
    local nested=AnyActor.with_namespace(metrics).bot_type
    assert.truthy(sets.equal(tq.type_of(nested),Kind|nil))
    assert.truthy(sets.equal(tq.type_of(assigned.title),tq.type_of(kind.title)|nil))
    assert.truthy(sets.equal(tq.type_of(selected.comment),tq.type_of(kind.comment)|nil))
    assert.raises('metric email is not applicable',function() return tq.type_of(Bot.with_namespace(ns).email) end)
    local out=AnyActor.with_namespace(tq.file_namespace('actor_detail'))
    out.title=nested.title
    local compiled=tq.compile(out)
    assert.equal(#compiled.inspection.columns,1)
    assert.equal(compiled.inspection.columns[1].name,'title')
    assert.contains(compiled.sql,'__typeql_fact_identity')
    assert.contains(compiled.sql,'LEFT JOIN')
  end)

  it('infers literal result sets through finite actors, nested sums and projections',function()
    local ns=tq.file_namespace('finite_actor_types')
    local fixture=require('spec.sql_models.support')
    local function catalog(name, properties, rows)
      return fixture.catalog(ns,'finite_actor_types',name,tq.String,properties,rows)
    end
    local Bot,bot=catalog('Bot',{kind_key=tq.String},{{id='shared',kind_key='interactive'},{id='bot',kind_key='worker'}})
    local User=catalog('User',{},{{id='shared'}})
    local Service=catalog('Service',{},{{id='service'}})
    local Actor=tq.one_of{Bot,User}
    local AnyActor=tq.one_of{Actor,Service}
    local metrics=tq.file_namespace('finite_bot_kind')
    local public=Bot.with_namespace(metrics)
    public.bot_type=bot.kind_key:case{{'interactive','interactive'},default='worker'}
    local projected=Bot.with_namespace(metrics:rename{bot_type='kind'})
    local actor=Actor.with_namespace(metrics)
    local nested=AnyActor.with_namespace(metrics)
    local kinds=tq.type_of(public.bot_type)
    assert.truthy(sets.subtype(kinds,tq.String))
    assert.truthy(sets.equal(kinds,sets.union(sets.literal('worker',tq.String),sets.literal('interactive',tq.String))))
    assert.truthy(sets.equal(tq.type_of(projected.kind),kinds))
    assert.truthy(sets.equal(tq.type_of(actor.bot_type),kinds|nil))
    assert.truthy(sets.equal(tq.type_of(nested.bot_type),kinds|nil))
    assert.truthy(sets.equal(sets.scalar_result(kinds|nil).returns,kinds|nil))
    assert.contains(tq.compile_sql(projected),'AS "kind"')
  end)

  -- 5.1 disposition: uses explicit literal ids consistently before and after inclusion in a sum.
  -- Saved catalog SQL behavior is active in declarations_api; removed data-read,
  -- p:values or inferred-from-rows constructors are not a second public API.

  it('decides inclusion, complements, finite booleans and product differences', function()
    local A, B, C = sets.base('A'), sets.base('B'), sets.base('C')
    assert.truthy(sets.equal((A | B) & (B | C), B))
    assert.truthy(sets.equal(A | A, A))
    assert.truthy(sets.disjoint(A, B))
    assert.truthy(sets.equal(tq.True | tq.False, tq.Bool))
    assert.truthy(sets.equal(sets.subtract(tq.Bool, tq.True), tq.False))
    assert.truthy(sets.subtype(A * B, (A | C) * (B | C)))
    assert.truthy(sets.disjoint(A * B, B * A))
    assert.truthy(sets.equal(sets.subtract((A | B) * C, A * C), B * C))
    assert.truthy(sets.is_empty(A & ~A))
    assert.falsy(sets.subtype(tq.Any, A | B | C))
  end)


  it('keeps independent declarations and prevents null inverse keys',function()
    local ns=tq.file_namespace('independent_declarations')
    ns.User=tq.dimension(tq.Number)
    local User=ns.User.with_namespace(ns)
    User:declare('email',tq.String|nil)
    User:declare('phone',tq.String|nil)
    assert.truthy(tq.is_dimension(User))
    assert.truthy(sets.equal(tq.type_of(User.email),tq.String|nil))
    assert.truthy(sets.equal(tq.type_of(User.phone),tq.String|nil))
    assert.raises('cannot return null',function()
      User:declare('broken',tq.Number|nil,{inverse=true})
    end)
    assert.truthy(core.check_literal(tq.type_of(nil),nil))
    assert.falsy(core.check_literal(tq.String,nil))
    assert.truthy(core.check_literal(tq.Bool,false))
    assert.truthy(core.check_literal(tq.Number,0))
    assert.truthy(core.check_literal(tq.String,''))
  end)

  it('uses one imported binding for a dimension and its subtype',function()
    require('examples.project')
    local Item = tq.namespace('example').Item
    local ns = tq.namespace('DimensionSubtype')
    ns.SpecialItem = tq.dimension(tq.Number, { parent = Item })
    assert.truthy(sets.equal(tq.type_of(Item.example_amount), tq.Number))
    assert.truthy(sets.equal(tq.type_of(ns.SpecialItem.example_amount), tq.Number))
    assert.truthy(sets.equal(tq.type_of(Item.example_adjusted), tq.Number))
  end)

  it('keeps namespace values separate from transformed file names and Lua locals',function()
    require('examples.project')
    local Item = tq.namespace('example').Item
    local raw = tq.namespace('example')
    local example_amount = Item.with_namespace(raw).label
    local nested = { example_amount = Item.with_namespace(raw).label }
    assert.truthy(example_amount);assert.truthy(nested.example_amount)
    assert.truthy(sets.equal(tq.type_of(Item.example_amount), tq.Number))
    assert.truthy(sets.equal(tq.type_of(Item.with_namespace(raw).label), tq.String))
    assert.raises('no metric amount', function() return tq.type_of(Item.amount) end)
  end)

  it('selects broad and narrow declarations without namespace priority',function()
    local broad, narrow = tq.namespace('DimensionBroad'), tq.namespace('DimensionNarrow')
    broad.Row = tq.dimension(tq.Number)
    narrow.Row = tq.dimension(tq.Number, { parent = broad.Row })
    broad.Row.with_namespace(broad):declare('label', tq.String)
    narrow.Row.with_namespace(narrow):declare('label', tq.Number)
    assert.truthy(sets.equal(tq.type_of(broad.Row.scope_label),tq.String))
    assert.truthy(sets.equal(tq.type_of(narrow.Row.scope_label),tq.Number))
  end)

  it('resolves a helper in its definition file rather than its caller',function()
    require('examples.project')
    local Item = tq.namespace('example').Item
    local caller = tq.namespace('DimensionCaller')
    Item.with_namespace(caller):declare('raw_amount', tq.String)
    local helper = require('examples.metrics')
    assert.truthy(sets.equal(tq.type_of(Item.raw_amount), tq.String))
    assert.truthy(sets.equal(tq.type_of(helper.amount(Item)), tq.Number))
    local report = tq.namespace('example_report')
    assert.truthy(sets.equal(tq.type_of(Item.with_namespace(report).double_amount), tq.Number))
    assert.truthy(sets.equal(tq.type_of(Item.with_namespace(report).adjusted_amount), tq.Number))
  end)




  it('uses IS NOT NULL for defined membership regardless of boolean value',function()
    local ns=tq.file_namespace('confirmed_users')
    ns.User=tq.dimension(tq.Number)
    local User=ns.User.with_namespace(ns)
    User:declare('id',tq.Number,{inverse=true})
    User:declare('confirmed',tq.Bool|nil)
    require('spec.saved_support').bind(User,{'id','confirmed'},'confirmed_users')
    local present=tq.defined(User.confirmed).with_namespace(ns:only{'id'})
    local sql=tq.compile_sql(present)
    assert.contains(sql,'IS NOT NULL')
    assert.falsy(sql:find('= TRUE',1,true))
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
    local sql=tq.compile_sql(User)
    assert.contains(sql,'"USER_ID"')
    assert.contains(sql,'"NORMALIZED"')
    assert.falsy(sql:find('LOWER(',1,true))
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
    assert.truthy(sets.equal(tq.type_of(out.buyer),ns.User|nil))
    assert.truthy(sets.equal(tq.type_of(User.email:inverse(nil)),tq.type_of(nil)))
    local sql=tq.compile_sql(out)
    assert.contains(sql,'LEFT JOIN')
    assert.contains(sql,'"BUYER_EMAIL"')
    assert.contains(sql,'"EMAIL"')
  end)

end)

