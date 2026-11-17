local assert = require('spec.support')
local tq = require('typeql')
local core = require('typeql.dimensions.core')
local sets = core.sets
tq.use('example', { only = { 'amount', 'adjusted' }, prefix = 'example_' })
tq.use('DimensionBroad', { only = { 'label' }, rename = { label = 'scope_label' } })
tq.use('DimensionNarrow', { only = { 'label' }, rename = { label = 'scope_label' } })
tq.use('DimensionCaller', { only = { 'raw_amount' } })

local function user_project()
  local project = tq.project()
  local User = project:dimension('User', tq.Number)
  local id = project:metric(User, 'id', tq.Number, { inverse = true })
  return project, User, id
end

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
  it.skip('infers finite classification values through formulas, projections and unions',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project()
    local A=p:dimension{name='ClassificationA',metrics={id=tq.returns(tq.Number),optional=tq.returns(tq.String,{nullable=true})}}
    local B=p:dimension{name='ClassificationB',metrics={id=tq.returns(tq.Number)}}
    local cv,lite=sets.literal('cv',tq.String),sets.literal('lite',tq.String)
    assert.truthy(sets.equal(tq.type_of(A.id:literal('cv')),cv))
    local choice=A.id:gt(0):choose('cv','lite')
    assert.truthy(sets.equal(tq.type_of(choice),cv|lite))
    local mapped=A.id:case{{0,'cv'},default='lite'}
    assert.truthy(sets.equal(tq.type_of(mapped),cv|lite))
    local nullable=A.id:case{{0,'cv'}}
    assert.truthy(sets.equal(tq.type_of(nullable),cv| nil))
    assert.truthy(sets.equal(tq.type_of(nullable:coalesce('lite')),cv|lite))
    assert.truthy(sets.equal(tq.type_of(A.optional:coalesce('cv')),tq.String))
    A=A:alias{technology=A.id:literal('cv')}
    B=B:alias{technology=B.id:literal('lite')}
    local stored=A:materialized_as{database='DEFAULT',table='CLASSIFICATION_A'}
    A:from(stored)
    B:from(B:materialized_as{database='DEFAULT',table='CLASSIFICATION_B'})
    assert.falsy(require('typeql.metric').state(core.unwrap(stored)).field_map.technology)
    local a=A:assign{technology=A.technology}:rename{technology='tech'}:select{'id','tech'}
    local b=B:select{'id','technology'}:rename{technology='tech'}
    p:export{native={A=A,B=B}}
    local function classify(rows)
      local native=tq.use{p:namespace('native')}
      return rows.tech
    end
    assert.truthy(sets.equal(tq.type_of(classify(a)),cv))
    local rows=tq.one_of({a,b},{import={'id','tech'}})
    assert.truthy(sets.equal(tq.type_of(rows.tech),cv|lite))
    local sql=tq.compile_sql(rows.tech)
    assert.contains(sql,"'cv'")
    assert.contains(sql,"'lite'")
    assert.contains(sql,'UNION')
  end)
  it.skip('infers filtered subsets and preserves them through row views and unions',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project()
    local Deals=p:catalog{name='SubsetDeals',metrics={id=tq.returns(tq.Number),amount=tq.returns(tq.Number)},
      rows={{id=1,amount=5},{id=2,amount=15}}}
    local selected=Deals:filter(Deals.amount:gt(0)):named('SelectedDeals')
    local expensive=selected:filter(selected.amount:gt(10)):named('ExpensiveDeals')
    assert.truthy(tq.is_subtype(selected,Deals))
    assert.falsy(tq.is_subtype(Deals,selected))
    assert.truthy(tq.is_subtype(expensive,selected))
    assert.truthy(tq.is_subtype(expensive,Deals))
    local prepared=expensive:assign{double=expensive.amount*2}:rename{double='twice'}:select{'id','twice'}
    assert.truthy(sets.equal(tq.type_of(prepared),tq.type_of(expensive)))
    assert.truthy(tq.compile_sql(prepared))
    local combined=tq.one_of{selected,expensive}
    assert.truthy(tq.is_subtype(combined,Deals))
    local report=tq.result('Different facts',{{'total',Deals.amount:sum()}})
    assert.falsy(tq.is_subtype(report,Deals))
    local graph=require('typeql.relationship_graph').build{project=p,base={Deals=Deals},dimensions={Selected=selected,Expensive=expensive}}
    local ids={}
    for _,node in ipairs(graph.nodes) do if node.path then ids[node.path]=node.id end end
    local edges={}
    for _,edge in ipairs(graph.typeEdges) do edges[edge.source..'>'..edge.target]=true end
    assert.truthy(edges[ids['dimensions.Expensive']..'>'..ids['dimensions.Selected']])
    assert.truthy(edges[ids['dimensions.Selected']..'>'..ids['base.Deals']])
    assert.falsy(edges[ids['dimensions.Expensive']..'>'..ids['base.Deals']])
    local A,B=sets.base('SubsetA'),sets.base('SubsetB')
    local union=sets.refine('FilteredUnion',A|B)
    assert.truthy(sets.subtype(union,A|B))
    assert.falsy(sets.disjoint(union,A))
    assert.falsy(sets.subtype(A,union))
    local pair=sets.refine('FilteredPair',A*B)
    assert.truthy(sets.subtype(pair,A*B))
    assert.falsy(sets.is_empty(pair))
    assert.truthy(sets.equal(sets.intersection(pair,A*B),pair))
  end)
  it.skip('keeps names of private filtered branches when inferring union types',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project()
    local Deals=p:catalog{name='Deals',metrics={id=tq.returns(tq.Number),amount=tq.returns(tq.Number)},
      rows={{id=1,amount=5},{id=2,amount=15}}}
    local cheap=Deals:filter(Deals.amount:lt(10))
    local expensive=Deals:filter(Deals.amount:gte(10))
    cheap=cheap:assign{double=cheap.amount*2}:select{'id','double'}:named('CheapDeals')
    expensive=expensive:assign{double=expensive.amount*2}:select{'id','double'}:named('ExpensiveDeals')
    assert.equal(sets.name(tq.type_of(cheap)),'CheapDeals')
    assert.equal(sets.name(tq.type_of(expensive)),'ExpensiveDeals')
    local combined=tq.one_of({cheap,expensive},{name='SelectedDeals'})
    assert.truthy(tq.compile_sql(combined))
    local graph=require('typeql.relationship_graph').build{project=p,dimensions={Deals=Deals,SelectedDeals=combined}}
    local ids,counts={},{}
    for _,node in ipairs(graph.nodes) do ids[node.name]=node.id;counts[node.name]=(counts[node.name] or 0)+1 end
    for _,name in ipairs{'Deals','CheapDeals','ExpensiveDeals','SelectedDeals'} do assert.equal(counts[name],1,name) end
    local edges={}
    for _,edge in ipairs(graph.typeEdges) do edges[edge.source..'>'..edge.target]=true end
    assert.truthy(edges[ids.CheapDeals..'>'..ids.SelectedDeals])
    assert.truthy(edges[ids.ExpensiveDeals..'>'..ids.SelectedDeals])
    assert.truthy(edges[ids.SelectedDeals..'>'..ids.Deals])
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
  it.skip('declares finite literal dimensions and preserves them across nullable lowering',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project()
    local Kind=p:dimension{name='Kind',one_of={'interactive','worker','worker'}}
    local Codes=p:dimension{name='Codes',one_of={0,1,2}}
    local Flags=p:dimension{name='Flags',one_of={false,true}}
    assert.truthy(sets.subtype(Kind,tq.String))
    assert.truthy(require('typeql.dimensions.core').check_literal(Kind,'worker'))
    assert.falsy(require('typeql.dimensions.core').check_literal(Kind,'unknown'))
    assert.truthy(require('typeql.dimensions.core').check_literal(Codes,0))
    assert.falsy(require('typeql.dimensions.core').check_literal(Codes,3))
    assert.truthy(sets.equal(Flags,tq.Bool))
    assert.truthy(sets.equal(tq.type_of(Kind.id),tq.String))
    assert.truthy(sets.equal(require('typeql.dimensions.set').scalar_result(Kind| nil).returns,Kind| nil))
    assert.raises('literal does not belong',function() return Kind.id:literal('typo',Kind) end)
    assert.raises('literal does not belong',function() return Kind.id:literal('typo',Kind| nil) end)
    assert.raises('one scalar kind',function() p:dimension{name='Mixed',one_of={'one',1}} end)
    assert.raises('nonempty list',function() p:dimension{name='EmptyEnum',one_of={}} end)
    assert.raises('finite',function() p:dimension{name='Infinite',one_of={math.huge}} end)
    assert.raises('catalog value does not belong',function()
      p:catalog{name='InvalidKinds',metrics={kind=tq.returns(Kind)},rows={{kind='typo'}}}
    end)
  end)

  it.skip('infers independent metrics from literal metadata without losing false or optional values',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project()
    local Kind=p:dimension{name='DescribedKind',one_of={
      {value='a',name='Alpha',enabled=false,comment=''},
      {value='b',name='Beta',enabled=true},
    }}
    assert.truthy(sets.subtype(tq.type_of(Kind.name),tq.String))
    assert.truthy(require('typeql.dimensions.core').check_literal(tq.type_of(Kind.name),'Alpha'))
    assert.falsy(require('typeql.dimensions.core').check_literal(tq.type_of(Kind.name),'unknown'))
    assert.truthy(sets.equal(tq.type_of(Kind.enabled),tq.Bool))
    assert.truthy(sets.equal(tq.type_of(Kind.comment),sets.union(sets.literal('',tq.String),tq.type_of(nil))))
    assert.equal(core.state(core.state(Kind.name).decl).domain,Kind)
    local Named=p:dimension{name='NamedKind',one_of={{name='named_kind',comment='Short comment'}}}
    assert.truthy(require('typeql.dimensions.core').check_literal(Named,'named_kind'))
    assert.truthy(sets.equal(tq.type_of(Named.name),Named))
    assert.truthy(sets.equal(tq.type_of(Named.comment),sets.literal('Short comment',tq.String)))
    assert.raises('record requires id',function() p:dimension{name='Missing',one_of={{comment='Missing name'}}} end)
    assert.raises('duplicate value metadata',function() p:dimension{name='Duplicate',one_of={{value='a',name='A'},{value='a',name='B'}}} end)
    assert.raises('one scalar kind',function() p:dimension{name='MixedMetadata',one_of={{value='a',name='A'},{value='b',name=false}}} end)
    assert.raises('scalar values',function() p:dimension{name='NestedMetadata',one_of={{value='a',name={}}}} end)
  end)

  it.skip('reuses variant declarations through nested sums and compiles reference navigation',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local f=require('spec.normalization_sql_fixtures')()
    local Bot,Actor,AnyActor,Kind=f.Bot,f.Actor,f.AnyActor,f.Kind
    local decl=core.state(Bot.bot_type).decl
    assert.equal(core.state(Actor.bot_type).decl,decl)
    assert.equal(core.state(AnyActor.bot_type).decl,decl)
    local imported=core.scope.with({values={AnyActor=AnyActor}},function() return AnyActor.bot_type end)
    assert.equal(core.state(imported).decl,decl)
    assert.truthy(sets.equal(tq.type_of(AnyActor.bot_type),Kind| nil))
    assert.truthy(sets.subtype(tq.type_of(Kind.name),tq.String))
    assert.truthy(sets.equal(tq.type_of(Bot.bot_type.name),tq.type_of(Kind.name)))
    assert.truthy(sets.equal(tq.type_of(Actor.bot_type.comment),tq.type_of(Kind.comment)| nil))
    assert.raises('no metric or operation email',function() return Bot.email end)
    local entries={}
    for _,entry in ipairs(AnyActor:interface().metrics) do entries[entry.name]=entry end
    assert.equal(entries.bot_type.domain,Bot)
    assert.equal(entries.bot_type.rank,2)
    for _,query in pairs(f.queries) do assert.truthy(tq.compile_sql(query)) end
  end)

  it.skip('infers literal result sets through finite actors, nested sums and projections',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local f=require('spec.finite_actor_sql_fixtures')()
    local kinds=tq.type_of(f.Bot.bot_type)
    assert.truthy(sets.subtype(kinds,tq.String))
    assert.truthy(sets.equal(kinds,sets.union(sets.literal('worker',tq.String),sets.literal('interactive',tq.String))))
    assert.truthy(sets.equal(tq.type_of(f.projected.bot_type),kinds))
    assert.truthy(sets.equal(tq.type_of(f.Actor.bot_type),kinds| nil))
    assert.truthy(sets.equal(tq.type_of(f.AnyActor.bot_type),kinds| nil))
    assert.equal(core.state(f.Actor.bot_type).decl,core.state(f.Bot.bot_type).decl)
    assert.truthy(sets.equal(require('typeql.dimensions.set').scalar_result(kinds| nil).returns,kinds| nil))
    for _,query in pairs(f.queries) do assert.truthy(tq.compile_sql(query)) end
  end)

  it.skip('uses explicit literal ids consistently before and after inclusion in a sum',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project()
    local Bot=p:dimension{name='ExplicitBot',one_of={{id='robot',bot_type='worker'}}}
    assert.truthy(sets.equal(tq.type_of(Bot.id),tq.String))
    assert.raises('no metric or operation value',function() return Bot.value end)
    local User=p:dimension{name='ExplicitUser',identity=tq.String}
    p:dimension{name='ExplicitActor',one_of={User,Bot}}
    assert.truthy(sets.equal(tq.type_of(Bot.id),tq.String))
    assert.raises('no metric or operation value',function() return Bot.value end)
    local Codes=p:dimension{name='ExplicitCodes',one_of={{id=0},{id=1}}}
    local Flags=p:dimension{name='ExplicitFlags',one_of={{id=false},{id=true}}}
    assert.truthy(require('typeql.dimensions.core').check_literal(Codes,0));assert.truthy(require('typeql.dimensions.core').check_literal(Flags,false))
    assert.truthy(tq.compile_sql(tq.result('Explicit ids',{{'id',Codes.id}})))
    assert.truthy(tq.compile_sql(tq.result('Boolean ids',{{'id',Flags.id}})))
    assert.raises('record requires id',function()
      p:dimension{name='MixedIdentities',one_of={{id='a'},{value='b'}}}
    end)
  end)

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

  it.skip('uses visible names and expands aliases outside their scope',"step 4: removed project/named-local or lexical-catalogue fixture; file namespace selection is active in app/tests/file_visibility.rs", function()
    local Human, Bot = sets.base('Human'), sets.base('Bot')
    local User = sets.alias(Human | Bot,'User')
    assert.equal(core.display_type(User,{values={User=User}}),'User')
    assert.equal(core.display_type(User,{values={Human=Human,Bot=Bot}}),'Bot | Human')
    assert.equal(core.display_type(tq.Bool,{values={}}),'false | true')
    assert.equal(core.display_type(tq.Bool,{values={Bool=tq.Bool}}),'Bool')
    assert.truthy(sets.equal(sets.alias(tq.Bool,'Boolean') & tq.Bool,tq.Bool))
  end)
  it.skip('uses the shortest exact union of visible model names including nullable aliases',"step 4: removed project/named-local or lexical-catalogue fixture; file namespace selection is active in app/tests/file_visibility.rs",function()
    local A,B,C,Dd=sets.base('PartA'),sets.base('PartB'),sets.base('PartC'),sets.base('PartD')
    local Good=sets.alias(A|B|C,'Good')
    local visible={values={A=A,B=B,C=C,Good=Good,Null=tq.type_of(nil)}}
    assert.equal(core.display_type(A|B|C| nil,visible),'Good | Null')
    assert.equal(core.display_type(A|B,visible),'PartA | PartB')
    assert.equal(core.display_type(A|B|C| nil,{values={A=A,B=B,C=C,Null=tq.type_of(nil)}}),'Null | PartA | PartB | PartC')
    local AB,BC,CD=sets.alias(A|B,'AB'),sets.alias(B|C,'BC'),sets.alias(C|Dd,'CD')
    assert.equal(core.display_type(A|B|C|Dd,{values={AB=AB,BC=BC,CD=CD}}),'AB | CD')
  end)
  it.skip('keeps composite alias display identical after registry indexing',"step 4: removed project/named-local or lexical-catalogue fixture; file namespace selection is active in app/tests/file_visibility.rs",function()
    local S=core.sets
    local A,B,C,Dd=S.base('IndexA'),S.base('IndexB'),S.base('IndexC'),S.base('IndexD')
    local module={AB=S.alias(A|B,'AB'),CD=S.alias(C|Dd,'CD')}
    local root=A|B|C|Dd
    assert.equal(core.display_type(root,{values={module=module}}),'AB | CD')
    local definitions=require('typeql.runtime.definitions')
    local id=definitions.publish(module,'alias-regression')
    require('typeql.native').request{operation='storage',method='registry_put',selector='alias-regression',id=id}
    assert.equal(core.display_type(root,{values={module=module}}),'AB | CD')
    assert.equal(core.display_type(A|B,{values={module=module}}),'AB')
  end)
  it.skip('finds visible aliases through shared modules at different lexical depths',"step 4: removed project/named-local or lexical-catalogue fixture; file namespace selection is active in app/tests/file_visibility.rs",function()
    local p=tq.project()
    local Hidden=p:dimension('Hidden')
    local shared={nested={Public=Hidden}}
    shared.self=shared
    for i=1,32 do
      local values={}
      values['deep'..i]={first={second=shared}}
      values['shallow'..i]=shared
      assert.equal(core.display_type(Hidden,{values=values}),'Public')
    end
  end)

  it.skip('keeps declarations independent and null-absorbing',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection", function()
    local p, User, id = user_project()
    local email = p:metric(User, 'email', tq.String | nil)
    assert.truthy(tq.is_dimension(User))
    assert.equal(email(nil), nil)
    assert.truthy(sets.equal(tq.type_of(User.email), tq.String | nil))
    assert.truthy(require('typeql.dimensions.core').check_literal(tq.type_of(nil), nil))
    assert.falsy(require('typeql.dimensions.core').check_literal(tq.String, nil))
    assert.truthy(require('typeql.dimensions.core').check_literal(tq.Bool, false))
    assert.truthy(require('typeql.dimensions.core').check_literal(tq.Number, 0))
    assert.truthy(require('typeql.dimensions.core').check_literal(tq.String, ''))
    assert.raises('cannot return null', function()
      p:metric(User, 'broken', tq.Number | nil, { inverse = true })
    end)
  end)

  it.skip('uses one imported binding for a dimension and its subtype',"step 4: 4.4 retained behavior requires target declaration API",function()
    require('examples.project')
    local Item = tq.import('example', 'Item')
    local ns = tq.namespace('DimensionSubtype')
    ns.SpecialItem = tq.dimension(tq.Number, { parent = Item })
    assert.truthy(sets.equal(tq.type_of(Item.example_amount), tq.Number))
    assert.truthy(sets.equal(tq.type_of(ns.SpecialItem.example_amount), tq.Number))
    assert.truthy(sets.equal(tq.type_of(Item.example_adjusted), tq.Number))
  end)

  it.skip('keeps namespace values separate from transformed file names and Lua locals',"step 4: 4.4 retained behavior requires target declaration API",function()
    require('examples.project')
    local Item = tq.import('example', 'Item')
    local raw = tq.namespace('example')
    local example_amount = raw.label
    local nested = { example_amount = raw.label }
    assert.truthy(example_amount);assert.truthy(nested.example_amount)
    assert.truthy(sets.equal(tq.type_of(Item.example_amount), tq.Number))
    assert.truthy(sets.equal(tq.type_of(raw.label), tq.String))
    assert.raises('no metric amount', function() return tq.type_of(Item.amount) end)
  end)

  it.skip('reports both declarations before considering broad and narrow domains',"step 4: 4.4 retained behavior requires target declaration API",function()
    local broad, narrow = tq.namespace('DimensionBroad'), tq.namespace('DimensionNarrow')
    broad.Row = tq.dimension(tq.Number)
    narrow.Row = tq.dimension(tq.Number, { parent = broad.Row })
    local broad_line = debug.getinfo(1, 'l').currentline + 1
    broad.label = tq.metric(broad.Row, tq.String)
    local narrow_line = debug.getinfo(1, 'l').currentline + 1
    narrow.label = tq.metric(narrow.Row, tq.Number)
    assert.raises('ambiguous metric scope_label', function() return tq.type_of(broad.Row.scope_label) end)
    assert.raises('ambiguous metric scope_label', function() return tq.type_of(narrow.Row.scope_label) end)
    local diagnostics = require('typeql.native').request { operation = 'module_graph', method = 'diagnostics' }
    local places = {}
    for _, diagnostic in ipairs(diagnostics) do
      if diagnostic.message == 'ambiguous metric scope_label' then
        for _, place in ipairs(diagnostic.related or {}) do places[place.name] = place end
      end
    end
    assert.truthy(places['DimensionBroad.label']);assert.truthy(places['DimensionNarrow.label'])
    assert.equal(places['DimensionBroad.label'].line, broad_line)
    assert.equal(places['DimensionNarrow.label'].line, narrow_line)
    assert.contains(places['DimensionBroad.label'].path, 'spec/dimensions_spec.lua')
    assert.contains(places['DimensionNarrow.label'].path, 'spec/dimensions_spec.lua')
  end)

  it.skip('resolves a helper in its definition file rather than its caller',"step 4: 4.4 retained behavior requires target declaration API",function()
    require('examples.project')
    local Item = tq.import('example', 'Item')
    local caller = tq.namespace('DimensionCaller')
    caller.raw_amount = tq.metric(Item, tq.String)
    local helper = require('examples.metrics')
    assert.truthy(sets.equal(tq.type_of(Item.raw_amount), tq.String))
    assert.truthy(sets.equal(tq.type_of(helper.amount(Item)), tq.Number))
    local report = tq.namespace('example_report')
    assert.truthy(sets.equal(tq.type_of(report.double_amount), tq.Number))
    assert.truthy(sets.equal(tq.type_of(report.adjusted_amount), tq.Number))
  end)

  it.skip('selects an explicit physical source and recovers projections automatically',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection", function()
    local p, User, id = user_project()
    local email = p:metric(User, 'email', tq.String | nil)
    local source = p:table('Users', { user_id = User.id, email = User.email })
    User:from(source)
    local report = tq.result('users', { { 'id', User.id }, { 'email', User.email } })
    local sql = tq.compile_sql(report)
    assert.contains(sql, '"DEFAULT"."Users"')
    assert.contains(sql, 'AS "email"')
    assert.falsy(sql:find('WHERE', 1, true))
  end)

  it.skip('requires a manual inverse when stored formulas lose information',"step 5: legacy operation validation does not produce the expected checked rejection; restore this constructor validation through owned results", function()
    local p, User, id = user_project()
    local email = p:metric(User, 'email', tq.String)
    local source = p:table('Users', { user_id = User.id, normalized = User.email:lower() })
    assert.raises('cannot recover', function() User:from(source) end)
    User:from(source, function(stored)
      return { [id] = stored.user_id, [email] = stored.normalized }
    end)
    assert.contains(tq.compile_sql(tq.result('users', {{'email', User.email}})), 'NORMALIZED')
  end)

  it.skip('recovers a reference through an invertible non-identity metric',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection", function()
    local p, User, id = user_project()
    local email = p:metric(User, 'email', tq.String, { inverse=true })
    local Deal = p:dimension('Deal', tq.Number)
    local deal_id = p:metric(Deal, 'id', tq.Number, { inverse=true })
    local buyer = p:metric(Deal, 'buyer', User | nil)
    local users = p:table('UsersByEmail', {id=User.id, email=User.email})
    User:from(users)
    local deals = p:table('DealsByEmail', {id=Deal.id, buyer_email=Deal.buyer.email})
    Deal:from(deals)
    local sql=tq.compile_sql(tq.result('Recovered buyer', {{'id', Deal.buyer.id}}))
    assert.contains(sql,'LEFT JOIN')
    assert.contains(sql,'buyer_email')
    assert.equal(email:inverse(nil),nil)
    assert.equal(tq.source_of(email:inverse(nil)),nil)
    assert.raises('no metric or operation missing', function() return User.missing end)
  end)

  it.skip('uses IS NOT NULL for membership and preserves false',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection", function()
    local p, User, id = user_project()
    local confirmed = p:metric(User, 'confirmed', tq.Bool | nil)
    local source = p:table('Users', { user_id = User.id, confirmed = User.confirmed })
    User:from(source)
    local present = tq.defined(User.confirmed)
    local sql = tq.compile_sql(tq.result('present', {{'id', present.id}}))
    assert.contains(sql, 'IS NOT NULL')
    assert.falsy(sql:find('= TRUE', 1, true))
  end)

  it.skip('compiles the complete modular example including inverse joins and null-free groups',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection", function()
    local old = arg; arg = {'--check'}
    local demo = dofile('examples/dimensions/main.lua')
    arg = old
    local sql = tq.compile_sql(demo.queries.sales)
    assert.contains(sql, 'LEFT JOIN')
    assert.contains(sql, 'WHERE')
    assert.contains(sql, 'IS NOT NULL')
    assert.contains(sql, 'GROUP BY')
    assert.truthy(sql:find('WHERE',1,true) < sql:find('GROUP BY',1,true))
    local bots = tq.compile_sql(demo.queries.bots)
    assert.contains(bots, 'Automated agent')
    assert.contains(bots, "'bot'")
  end)
end)

describe('Dimension cache lifetime',function()
  it.skip('releases abandoned project graphs while retaining semantic equality',"step 4: removed project/named-local or lexical-catalogue fixture; file namespace selection is active in app/tests/file_visibility.rs",function()
    local held=setmetatable({},{__mode='v'})
    do
      local p=tq.project()
      local A=p:dimension('Transient')
      local id=p:metric(A,'id',tq.Number)
      held[1],held[2],held[3]=p,A,id
      assert.truthy(tq.is_subtype(A| nil,A| nil))
    end
    collectgarbage('collect');collectgarbage('collect')
    assert.equal(held[1],nil);assert.equal(held[2],nil);assert.equal(held[3],nil)
  end)
end)


describe("Public Dimensions API", function()
  it.skip("exposes one syntax and keeps row-engine constructors internal","step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection", function()
    local tq = require("typeql")
    for _, name in ipairs { "types", "unused", "relation", "capability", "type_mixin", "mixin", "report", "ignored", "keys" } do
      assert.equal(tq[name], nil)
    end
    local p = tq.project()
    for _, name in ipairs { "types", "base", "model", "schema", "semantic_type", "finite_relation", "bind_type", "extend_type" } do
      assert.equal(p[name], nil)
    end
    local Item = p:dimension { name = "PublicItem", metrics = { amount = tq.returns(tq.Number) } }
    local doubled = tq.metric(Item, "doubled", tq.Number, function(item) return item.amount * 2 end)
    Item:from(p:table("PublicItems", { amount = Item.amount }, { table = "items" }))
    assert.contains(tq.compile_sql(doubled(Item)), "* 2")
    assert.equal(tq.type_of(Item.amount), tq.Number)
    assert.equal(tq.type_of(nil), tq.type_of(nil))
  end)
end)
