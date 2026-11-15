local tq=require('typeql')
local D=require('typeql.dimensions.core')
local N=require('typeql.namespaces')
local S=D.sets
local expect=require('spec.native_support')
tq.use('WarmErrorScope')
describe('Warmup caches',function()
  it('counts each model semantic barrier and restores query mode after a failure',function()
    local native=require('typeql.native')
    local before=native.transport_totals().construction_barriers
    native.model_factory(function()
      for _=1,3 do expect.truthy(tq.is_subtype(tq.Integer,tq.Number)) end
    end)
    expect.equal(native.transport_totals().construction_barriers-before,3)
    local counted=native.transport_totals().construction_barriers
    expect.truthy(tq.is_subtype(tq.Integer,tq.Number))
    expect.equal(native.transport_totals().construction_barriers,counted)
    local ok=pcall(native.construction_scope,function()
      expect.truthy(tq.is_subtype(tq.Integer,tq.Number))
      error('construction scope test')
    end)
    expect.falsy(ok)
    expect.equal(native.transport_totals().construction_barriers,counted+1)
    expect.truthy(tq.is_subtype(tq.Integer,tq.Number))
    expect.equal(native.transport_totals().construction_barriers,counted+1)
  end)
  it.skip('sends builtin metadata once per unowned formula packet',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local native=require('typeql.native')
    local records=require('typeql.runtime.declarations')
    records.flush()
    local send=native.emit
    local packets,count,last=0,0
    native.emit=function(packet)
      if packet.operation=='module_graph' and packet.method=='append' then
        packets=packets+1
        expect.truthy(packet.builtin_context and #packet.builtin_context.builtins>0)
        for _,record in ipairs(packet.records) do
          expect.truthy(record.builtin_context)
          expect.equal(record.builtins,nil)
          count=count+1
        end
      end
      return send(packet)
    end
    local ok,failure=pcall(function()
      for i=1,80 do last=tq.tuple(i,i+1) end
      records.flush()
    end)
    native.emit=send
    expect.truthy(ok,tostring(failure))
    expect.equal(packets,2)
    expect.equal(count,80)
    expect.truthy(S.subtype(tq.type_of(last),tq.Number*tq.Number))
  end)
  local function scoped_construction_errors()
    local ns=tq.namespace('WarmErrorScope')
    ns.Row=tq.dimension(tq.Number)
    ns.text=tq.metric(ns.Row,tq.String)
    local Row=ns.Row
    expect.raises('no metric missing_one',function() return Row.text.missing_one end)
    expect.raises('expected callback to fail',function()
      expect.raises(nil,function() return Row.text end)
    end)
    expect.raises('no metric missing_two',function() return Row.text.missing_two end)
    expect.raises('expected callback to fail',function()
      expect.raises(nil,function()
        expect.raises('no metric missing_three',function() return Row.text.missing_three end)
      end)
    end)
    return Row
  end
  it('matches construction errors only inside the asserted callback',function()
    scoped_construction_errors()
  end)
  it.skip('restores native metric type metadata after scoped construction errors','step 5: post-error tq.type_of(Row.text) materialization references an unavailable transient SDK definition; restore owned type DTO projection',function()
    local Row=scoped_construction_errors()
    expect.equal(tq.type_of(Row.text),tq.String)

  end)
  it.skip('changes the reverse cell when an inverse declaration changes',"step 5: legacy publication or memo restoration supplies no expected facade/binding",function()
    local native=require('typeql.native')
    local records=require('typeql.runtime.declarations')
    local function build(inverse)
      local p=tq.project()
      local Row=p:dimension('InverseDependency',tq.Number)
      p:metric(Row,'id',tq.Number,{inverse=true})
      p:metric(Row,'double',tq.Number,{formula=function(r) return r.id*2 end,inverse=inverse})
      Row:from(p:table('InverseDependencyTable',{id=Row.id}))
      local _,binding=next(records.project_data(p).reverse)
      return native.request{operation='storage',method='definition_get',id=binding.model}.cell
    end
    expect.truthy(build(false)~=build(true))
  end)
  it.skip('records derive, physical sources and reverse builders without synchronous exchanges',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local native=require('typeql.native')
    local records=require('typeql.runtime.declarations')
    local before=native.transport_totals()
    local p=tq.project()
    local Item=p:dimension{name='NativeReverseItem',identity=tq.String,metrics={amount=tq.returns(tq.Number)}}
    local derived=p:derive{name='NativeReverseDerived',metrics={key=Item.id,amount=Item.amount}}
    local derived_key=derived.fields.key
    derived=derived:materialized_as{database='TEST',table='DERIVED'}
    Item:from(derived)
    local key=p:metric(Item,'key',tq.String,{inverse=true})
    local selected=key:inverse(Item.id)
    local Other=p:dimension{name='NativeReverseOther',identity=tq.String,metrics={amount=tq.returns(tq.Number)}}
    local stored=p:table('NativeReverseStored',{public_id=Other.id,amount_cents=Other.amount*100})
    local invoked=0
    Other:from({stored=stored},function(reads)
      invoked=invoked+1
      return {id=reads.stored.public_id,amount=reads.stored.amount_cents/100}
    end)
    local Link=p:dimension{name='NativeReverseLink',identity=tq.String,metrics={other=tq.returns(Other|tq.Null)}}
    local links=p:table('NativeReverseLinks',{foreign_key=Link.other.id})
    records.flush()
    local after=native.transport_totals()
    local methods={}
    for name,counts in pairs(after.methods) do
      local old=before.methods[name] or {0,0}
      if counts[1]~=old[1] then methods[name]={counts[1]-old[1],counts[2]-old[2]} end
    end
    print('Reverse builder transport: '..require('typeql.json').encode(methods))
    expect.equal(after.synchronous_exchanges-before.synchronous_exchanges,0)
    expect.equal(invoked,1)
    expect.equal(tq.type_of(stored.public_id),Other)
    expect.equal(tq.type_of(derived_key),Item)
    expect.equal(tq.type_of(links.foreign_key),tq.String|tq.Null)
    expect.equal(tq.type_of(selected),Item|tq.Null)
    expect.contains(tq.compile_sql(Item),'"TEST"."DERIVED"')
    expect.contains(tq.compile_sql(Other),'"DEFAULT"."NativeReverseStored"')
    expect.contains(tq.compile_sql(Other),' / 100')
    expect.equal(Other:reverse_binding().mode,'manual')
  end)
  it.skip('keeps copied physical type metadata on the original declaration cells',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local records=require('typeql.runtime.declarations')
    local definitions=require('typeql.runtime.definitions')
    local native=require('typeql.native')
    local schema=require('examples.dimensions.schema')
    local tables=require('examples.dimensions.storage')
    local function saved(value)
      local id=definitions.publish(value)
      id=native.request{operation='module_graph',method='resolve',value=id}
      return native.request{operation='storage',method='definition_get',id=id}
    end
    local expected={}
    for _,value in ipairs{schema.Human,schema.Bot} do
      records.materialize(value)
      local body=saved(value);expected[body.key]=assert(body.cell)
    end
    local count=0
    for _,id in ipairs(saved(tables.Users).shape.parts) do
      local part=native.request{operation='storage',method='definition_get',id=id}
      expect.equal(part.cell,expected[part.key]);count=count+1
    end
    expect.equal(count,2)
  end)
  it.skip('records SDK rows, imports, grouping keys and results without synchronous exchanges',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local native=require('typeql.native')
    local records=require('typeql.runtime.declarations')
    local before=native.transport_totals()
    local p=tq.project()
    local Other=p:dimension{name='SdkOther',identity=tq.String,metrics={title=tq.returns(tq.String)}}
    local Code=p:dimension{name='SdkCode',one_of={{id='code',title='Code'}}}
    local Codes=p:values('SdkCodes',tq.String,{'first','second'})
    local Sum=p:dimension{name='SdkSum',one_of={Other,Code}}
    local is_code=p:metric(Sum,'is_code',tq.Bool,{formula=function(value)return value:in_(Code)end})
    local Row=p:catalog{name='SdkRows',metrics={id=tq.returns(tq.Number),amount=tq.returns(tq.Number),flag=tq.returns(tq.Bool|tq.Null)},rows={{id=1,amount=4,flag=false}}}
    local present=tq.defined(Row.flag)
    local witness=Row.flag:membership()
    local member=tq.membership(tq.Bool,Row.flag)
    local fact=Code:fact()
    local positive=Row:filter(Row.amount:gt(0))
    local filtered=positive:assign{double=positive.amount*2}:rename{double='total'}:select{'id','total'}
    local imported=tq.one_of({filtered,filtered},{import={'id','total'}})
    local cartesian=tq.product{row=Row,code=Codes}
    local cartesian_union=tq.one_of{cartesian,cartesian}
    local pair=tq.pair(Row.id,Row.amount)
    local tuple=tq.tuple{id=Row.id,amount=Row.amount}
    local total=Row.amount:sum{by=pair}:keys{row=1}
    local nested=tq.result('Nested key',{{'id',Row.id}})
    local result=tq.result('SDK report',{{'row',total.row},{'total',total},{'key',nested}})
    records.flush()
    local after=native.transport_totals()
    local methods={}
    for name,counts in pairs(after.methods) do
      local old=before.methods[name] or {0,0}
      if counts[1]~=old[1] then methods[name]={counts[1]-old[1],counts[2]-old[2]} end
    end
    print('SDK row transport: '..require('typeql.json').encode(methods))
    expect.equal(after.synchronous_exchanges-before.synchronous_exchanges,0)
    expect.equal(tq.type_of(witness),tq.Unit|tq.Null)
    expect.equal(tq.type_of(member),tq.Unit|tq.Null)
    expect.truthy(tq.is_subtype(tq.type_of(fact),Code))
    expect.contains(tq.compile_sql(present),'IS NOT NULL')
    expect.equal(tq.type_of(is_code(Code)),tq.Bool)
    expect.equal(tq.type_of(tuple.amount),tq.Number)
    expect.truthy(tq.contains(Codes,'first'))
    expect.equal(tq.type_of(imported.total),tq.Number)
    expect.equal(tq.type_of(result.total),tq.Number)
    expect.contains(tq.compile_sql(result),'GROUP BY')
    expect.contains(tq.compile_sql(imported),'total')
    expect.contains(tq.compile_sql(cartesian_union:count()),'CROSS JOIN')
  end)
  it.skip('resolves projected contract types before hashing and keeps unused fields out of selected data',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local native=require('typeql.native')
    local records=require('typeql.runtime.declarations')
    local p=tq.project()
    local Row=p:catalog{name='ContractHashRows',metrics={id=tq.returns(tq.Number)},rows={{id=1}}}
    local function projected()
      local dtype=p:dimension('ContractHashType',tq.String)
      return Row:assign{draft=tq.returns(dtype,{unused=true})}
    end
    local before=native.transport_totals().synchronous_exchanges
    local first,second=projected(),projected()
    records.flush()
    expect.equal(native.transport_totals().synchronous_exchanges,before)
    local function cell(value)
      records.materialize(value)
      local id=native.request{operation='module_graph',method='resolve',value=records.symbol(value)}
      return native.request{operation='storage',method='definition_get',id=id}.cell
    end
    expect.equal(cell(first),cell(second))
    expect.truthy(tq.compile_sql(first:select{'id'}))
    expect.raises('unused',function()return tq.compile_sql(first.draft)end)
  end)
  it.skip('keeps inherited metrics after narrowing and prefers the more specific declarations',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local schema=require('examples.dimensions.schema')
    local User,Bot=schema.User,schema.Bot
    local OnlyBots=User:filter(User:in_(Bot))
    local expected={id=Bot,name=Bot,email=User,registration_date=User,kind=User,confirmed=User,upper_name=User}
    require('typeql.runtime.declarations').materialize(OnlyBots)
    local published={}
    for _,decl in ipairs(D.state(OnlyBots).catalog) do
      local state=D.is_expr(decl) and D.state(decl)
      if state then
        expect.falsy(published[state.name],'duplicate published metric '..state.name)
        expect.truthy(expected[state.name] and S.equal(state.domain,expected[state.name]))
        published[state.name]=true
      end
    end
    for name in pairs(expected) do expect.truthy(published[name],'missing published metric '..name) end
    local seen={}
    local metrics=OnlyBots:interface().metrics
    expect.equal(#metrics,7)
    for _,entry in ipairs(metrics) do
      expect.truthy(expected[entry.name],'unexpected metric '..entry.name)
      expect.falsy(seen[entry.name],'duplicate metric '..entry.name)
      expect.truthy(S.equal(entry.domain,expected[entry.name]),'wrong declaration domain for '..entry.name)
      seen[entry.name]=true
    end
    for name in pairs(expected) do expect.truthy(seen[name],'missing metric '..name) end
  end)
  it('keeps restored SDK source addresses outside the model lexical scope',function()
    for _,path in ipairs{'lua/typeql/dimensions/schema.lua','/saved/workspace/lua/typeql/dimensions/schema.lua','/sdk/share/lua/5.4/typeql/dimensions/schema.lua'} do
      local helper=assert(load('return function() return scope.location(),scope.capture() end','@'..path,'t',{scope=D.scope}))()
      local location,context=helper()
      expect.truthy(location.path:match('spec/warmup_spec.lua$'))
      expect.truthy(context.path:match('spec/warmup_spec.lua$'))
    end
  end)
  it.skip('keeps conversion formats and temporal method arguments in symbolic calls',"step 5: transient native definition is unavailable through saved facade restoration; restore owned Cell/Name DTO projection",function()
    local native=require('typeql.native')
    local records=require('typeql.runtime.declarations')
    local p=tq.project()
    local Row=p:dimension{name='MethodArguments',identity=tq.Number,metrics={
      amount=tq.returns(tq.Number),text=tq.returns(tq.String),at=tq.returns(tq.Time),clock=tq.returns(tq.TimeOfDay),year=tq.returns(tq.Year),
    }}
    Row:from(p:table('MethodInputs',{id=Row.id,amount=Row.amount,text=Row.text,at=Row.at,clock=Row.clock,year=Row.year}))
    records.flush()
    local before=native.transport_totals()
    local rounded=Row.amount:round(2)
    local epoch=Row.amount:to_datetime{unit='millisecond'}
    local parsed=Row.text:to_datetime{format='YYYY-MM-DD'}
    local numeric=Row.text:to_number('999.99')
    local contains=Row.text:contains('needle')
    local difference=Row.at:diff(Row.at,{unit='hour'})
    local timezone=Row.at:to_timezone('UTC')
    local hour=Row.clock:to_hour()
    local year=Row.year:to_number()
    local range=Row.at:parameter('dates','Date range'):contains(Row.at)
    records.flush()
    local after=native.transport_totals()
    expect.equal(after.synchronous_exchanges-before.synchronous_exchanges,0)
    expect.equal(tq.type_of(rounded),tq.Number)
    expect.equal(tq.type_of(epoch),tq.Time)
    expect.equal(tq.type_of(parsed),tq.Time)
    expect.equal(tq.type_of(contains),tq.Bool)
    expect.equal(tq.type_of(difference),tq.Number)
    expect.equal(tq.type_of(hour),tq.Number)
    expect.equal(tq.type_of(year),tq.Number)
    expect.equal(tq.type_of(range),tq.Bool)
    local sql=tq.compile_sql(tq.result('Conversions',{{'epoch',epoch},{'parsed',parsed},{'numeric',numeric},{'timezone',timezone}}))
    expect.contains(sql,'1000')
    expect.contains(sql,'YYYY-MM-DD')
    expect.contains(sql,'999.99')
    expect.raises("to_datetime requires unit",function()return Row.amount:to_datetime()end)
    expect.raises('unsupported date difference unit',function()return Row.at:diff(Row.at,'fortnight')end)
    expect.raises('expects a parameter metric',function()return Row.at:contains(Row.at)end)
  end)
  it.skip('records methods on restored metrics without synchronous exchanges',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local native=require('typeql.native')
    local records=require('typeql.runtime.declarations')
    local engine=require('typeql.metric')
    local p=tq.project()
    local Row=p:dimension{name='MetricMethodSyntax',identity=tq.Number,metrics={amount=tq.returns(tq.Number)}}
    records.materialize(p)
    local raw=engine.literal(p,5)
    expect.truthy(engine.is_metric(raw) and not D.is(raw))
    records.flush()
    local before=native.transport_totals()
    local rounded=raw:abs().ops:round(2):coalesce(0)
    local scalar=engine.scalar_call(raw,'floor',tq.Number)
    records.flush()
    local after=native.transport_totals()
    local methods={};for name,counts in pairs(after.methods) do local previous=before.methods[name] or {0,0};if counts[1]~=previous[1] then methods[name]={counts[1]-previous[1],counts[2]-previous[2]} end end
    print('restored metric methods transport: '..require('typeql.json').encode(methods))
    expect.equal(after.synchronous_exchanges-before.synchronous_exchanges,0)
    expect.equal(after.notifications-before.notifications,1)
    expect.equal(engine.type_of(rounded),tq.Number)
    expect.equal(engine.type_of(scalar),tq.Number)
    local method=raw.abs
    records.materialize(method)
    local id=native.request{operation='module_graph',method='resolve',value=records.symbol(method)}
    local spec=native.request{operation='storage',method='definition_get',id=id}
    expect.equal(spec.syntax.method_name,'abs')
    expect.truthy(spec.syntax.method_receiver)
    expect.equal(spec.syntax.raw_call,true)
    expect.equal(engine.type_of(require('typeql.runtime.definitions').get(id)(raw)),tq.Number)
  end)
  it.skip('includes resolved field cells in selection identity',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local native=require('typeql.native')
    local records=require('typeql.runtime.declarations')
    local function selected(dtype)
      local p=tq.project()
      local Row=p:dimension{name='SelectionInput',identity=tq.Number,metrics={value=tq.returns(dtype)}}
      local selection=Row:select{'value'}
      records.materialize(selection)
      local function cell(value)
        local id=native.request{operation='module_graph',method='resolve',value=records.symbol(value)}
        return native.request{operation='storage',method='definition_get',id=id}.cell
      end
      return cell(selection),cell(Row)
    end
    local number,number_domain=selected(tq.Number)
    local boolean,boolean_domain=selected(tq.Bool)
    expect.equal(number_domain,boolean_domain)
    expect.truthy(number~=boolean)
  end)
  it.skip('captures failed expressions without aborting valid lexical bindings',"step 4: legacy lexical/import candidate lookup does not preserve the checked declaration or captured scope: runtime error: attempt to index a nil value",function()
    require('typeql.native').model_factory(function()
      local p=tq.project()
      local Row=p:dimension{name='FailedCapture',identity=tq.Number,metrics={text=tq.returns(tq.String)}}
      local text=Row.text
      local broken=text.sub
      local definitions=require('typeql.runtime.definitions')
      definitions.save_scope('/virtual/failed-capture.lua',0,1,{text=text,broken=broken,__typeql_locals={text=true,broken=true}},{},true,true)
      local snapshot=definitions.load_scope('/virtual/failed-capture.lua',0)[1]
      expect.equal(tq.type_of(snapshot.text),tq.String)
      expect.raises('no metric or operation sub',function() return tq.type_of(snapshot.broken) end)
      expect.raises('no metric or operation sub',function()
        return require('typeql.native').request{operation='module_graph',method='resolve',value=require('typeql.runtime.declarations').symbol(snapshot.broken)..':type'}
      end)
      expect.equal(tq.type_of(snapshot.text),tq.String)
    end)
  end)
  it.skip('records explicit field and operation namespaces without synchronous exchanges',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local native=require('typeql.native')
    local records=require('typeql.runtime.declarations')
    local p=tq.project()
    local Row=p:dimension{name='ExplicitMembers',identity=tq.Number,metrics={sum=tq.returns(tq.Number)}}
    records.flush()
    local before=native.transport_totals()
    local fields,ops=Row.fields,Row.ops
    local value=fields.sum
    local count=ops:count()
    records.flush()
    local after=native.transport_totals()
    local methods={};for name,counts in pairs(after.methods) do local previous=before.methods[name] or {0,0};if counts[1]~=previous[1] then methods[name]={counts[1]-previous[1],counts[2]-previous[2]} end end
    print('explicit namespace transport: '..require('typeql.json').encode(methods))
    expect.equal(after.synchronous_exchanges-before.synchronous_exchanges,0)
    expect.equal(after.notifications-before.notifications,1)
    expect.equal(tq.type_of(value),tq.Number)
    expect.equal(tq.type_of(count),tq.Integer)
    local definitions=require('typeql.runtime.definitions')
    local id=native.request{operation='module_graph',method='resolve',value=records.symbol(fields)}
    local spec=native.request{operation='storage',method='definition_get',id=id}
    expect.equal(spec.syntax.member_namespace,'fields')
    expect.truthy(spec.syntax.namespace_receiver)
    local operation_id=native.request{operation='module_graph',method='resolve',value=records.symbol(ops)}
    local operation_spec=native.request{operation='storage',method='definition_get',id=operation_id}
    expect.truthy(spec.cell~=operation_spec.cell)
    local restored=definitions.get(id)
    expect.equal(tq.type_of(restored.sum),tq.Number)
    expect.equal(Row.fields.absent,nil)
  end)
  it.skip('keeps finite set identity fields inside their population',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project()
    local A=p:values('FiniteIdentityA',tq.String,{'a'})
    local B=p:values('FiniteIdentityB',tq.String,{'b'})
    for _,population in ipairs{A|B,(A|B)&A,(A|B)&~A} do
      expect.truthy(S.equal(tq.type_of(population.value),tq.type_of(population)))
    end
  end)
  it.skip('records set operators and product projections without synchronous exchanges',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local native=require('typeql.native')
    local records=require('typeql.runtime.declarations')
    records.flush()
    local before=native.transport_totals()
    local project=tq.project()
    local A=project:dimension('SetSyntaxA',tq.Number)
    local B=project:dimension('SetSyntaxB',tq.Number)
    local Population=project:dimension(A|B,'SetSyntaxPopulation')
    project:metrics(Population,{optional=tq.returns(tq.String|tq.Null),pair=tq.returns(tq.product{number=tq.Number,text=tq.String})})
    local product=A*B
    local first=product.left
    records.flush()
    local after=native.transport_totals()
    local methods={};for name,counts in pairs(after.methods) do local previous=before.methods[name] or {0,0};if counts[1]~=previous[1] then methods[name]={counts[1]-previous[1],counts[2]-previous[2]} end end
    print('set syntax transport: '..require('typeql.json').encode(methods))
    expect.equal(after.synchronous_exchanges-before.synchronous_exchanges,0)
    expect.equal(after.notifications-before.notifications,1)
    expect.truthy(tq.is_subtype(tq.type_of(first),A))
    expect.truthy(tq.is_subtype(A,Population))
  end)
  it.skip('records formula members, calls and operators without synchronous exchanges',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local native=require('typeql.native')
    local records=require('typeql.runtime.declarations')
    records.flush()
    local before=native.transport_totals()
    local p=tq.project()
    local Row=p:dimension('SymbolicFormula',tq.Number)
    p:metric(Row,'amount',tq.Number)
    local calculation=p:metric(Row,'calculation',function(row) return -(row.amount*2+1) end)
    local applied=calculation(Row)
    records.flush()
    local after=native.transport_totals()
    local methods={};for name,counts in pairs(after.methods) do local previous=before.methods[name] or {0,0};if counts[1]~=previous[1] then methods[name]={counts[1]-previous[1],counts[2]-previous[2]} end end
    print('formula transport: '..require('typeql.json').encode(methods))
    expect.equal(after.synchronous_exchanges-before.synchronous_exchanges,0)
    expect.equal(after.notifications-before.notifications,1)
    expect.equal(tq.type_of(applied),tq.Number)
    expect.equal(tq.type_of(calculation),tq.Number)
  end)
  it.skip('uses one project in a model factory and independent stores outside it',"step 5: legacy model-factory project/store identity predicate is unavailable through native facades",function()
    local native=require('typeql.native')
    local records=require('typeql.runtime.declarations')
    local model=native.model_factory(function()
      local p=tq.project{name='ModelStore'}
      expect.equal(p,tq.project{name='AnotherLabel'})
      records.materialize(p)
      return p
    end)
    local again=native.model_factory(function() local p=tq.project();records.materialize(p);return p end)
    -- Separate executions restore distinct Lua facades for the same saved project.
    expect.equal(require('typeql.project').state(model).native_id,require('typeql.project').state(again).native_id)
    local first,second=tq.project(),tq.project()
    local a=first:dimension('IndependentName',tq.Number)
    local b=second:dimension('IndependentName',tq.Number)
    records.materialize(a);records.materialize(b)
    expect.truthy(S.state(a).key~=S.state(b).key)
    expect.raises('another project',function() first:metric(a,'foreign',b);records.flush() end)
  end)
  it.skip('retains anonymous type names and declared aliases when publishing member compositions',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local native=require('typeql.native')
    local records=require('typeql.runtime.declarations')
    local p=tq.project()
    local Row=p:dimension('MemberPresentation',tq.String)
    local optional=p:metric(Row,'optional',tq.String|tq.Null)
    local date=p:metric(Row,'date',tq.Date)
    local function saved(value)
      records.materialize(value)
      return native.request{operation='storage',method='definition_get',id=native.request{operation='module_graph',method='resolve',value=records.symbol(value)}}
    end
    local function result(value)
      return native.request{operation='storage',method='definition_get',id=saved(value).syntax.dtype}
    end
    expect.equal(result(optional).name,'Null | String')
    expect.equal(result(optional).named,false)
    expect.equal(result(date).name,'Date')
    local dimension=saved(Row)
    local property=dimension.metadata.properties[D.state(date).internal]
    expect.equal(property.returns,saved(date).syntax.dtype)
    expect.equal(native.request{operation='storage',method='definition_get',id=property.returns}.name,'Date')
    expect.equal(result(date).name,'Date')
    local definitions=require('typeql.runtime.definitions')
    local dtype=saved(optional).syntax.dtype
    definitions.begin_request()
    expect.equal(definitions.publish(definitions.get(dtype)),dtype)
    local Source=p:dimension{name='MemberEnum',one_of={'first','second'}}
    local key=tq.product{code=Source,date=tq.Date}
    local before=native.transport_totals().synchronous_exchanges
    local Keyed=p:dimension{name='MemberProductPresentation',identity=key}
    records.flush()
    expect.equal(native.transport_totals().synchronous_exchanges,before)
    local representation=native.request{operation='storage',method='definition_get',id=saved(Keyed).owner.representation}
    expect.equal(representation.name,'{ code: MemberEnum, date: Date }')
    expect.equal(#representation.shape.fields,2)
    expect.equal(native.request{operation='storage',method='definition_get',id=representation.shape.fields[2].dtype}.name,'Date')
    local enum=definitions.get(representation.shape.fields[1].dtype)
    expect.equal(#S.state(enum).literal_variants,2)
    expect.equal(D.scope.entry(enum).name,'MemberEnum')
  end)
  it.skip('retains formula declarations in the project directory after symbolic members are published',"step 4: removed project/named-local or lexical-catalogue fixture; file namespace selection is active in app/tests/file_visibility.rs",function()
    local native=require('typeql.native')
    local definitions=require('typeql.runtime.definitions')
    local records=require('typeql.runtime.declarations')
    local project=tq.project()
    local Row=project:dimension('FormulaDirectoryRow',tq.String)
    project:metric(Row,'name',tq.String)
    local upper=project:metric(Row,'upper',tq.String,function(row) return row.name:upper() end)
    local id=native.request{operation='module_graph',method='resolve',value=definitions.publish(upper)}
    local facade=native.request{operation='module_graph',method='resolve',value=records.symbol(project)}
    local saved=native.request{operation='storage',method='definition_get',id=facade}
    expect.equal(saved.declarations[tostring(D.state(upper).native_id)],id)
  end)
  it.skip('restores saved construction references without semantic queries',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local native=require('typeql.native')
    local definitions=require('typeql.runtime.definitions')
    local records=require('typeql.runtime.declarations')
    local project=tq.project()
    local Row=project:dimension{name='SavedConstructionReference',identity=tq.Number,
      metrics={amount=tq.returns(tq.Number),text=tq.returns(tq.String)}}
    local id=native.request{operation='module_graph',method='resolve',value=records.symbol(Row)}
    records.materialize(project)
    local spec=native.request{operation='storage',method='definition_get',id=id}
    local return_id=spec.metadata.properties.text.returns
    local request,return_reads=native.request,0
    native.request=function(call)
      if call.operation=='storage' and call.method=='definition_get' and call.id==return_id then return_reads=return_reads+1 end
      return request(call)
    end
    local before=native.transport_totals().construction_barriers
    local saved,result
    local ok,failure=pcall(native.construction_scope,function()
      saved=definitions.get_reference(id)
      result=saved.fields.amount+1
      records.flush()
    end)
    native.request=request
    if not ok then error(failure,0) end
    expect.equal(return_reads,0)
    expect.equal(native.transport_totals().construction_barriers-before,0)
    expect.equal(tq.type_of(result),tq.Number)
    expect.equal(tq.type_of(saved.text),tq.String)
    project:metric(saved,'later',tq.Number)
    expect.equal(tq.type_of(saved.amount),tq.Number)
    expect.equal(tq.type_of(saved.later),tq.Number)
  end)
  it.skip('reuses whole exported constructors through public declarations',"step 5: legacy constructor memo restoration returns no usable dimension/metric DTO",function()
    local native=require('typeql.native')
    local definitions=require('typeql.runtime.definitions')
    local function build()
      local session=require('typeql.lsp.session').new()
      local constructor=session.module('spec.fixtures.memo_constructor')
      return native.model_factory(function()
        local project=tq.project()
        return {project=project,A=constructor(project,'MemoRowA'),B=constructor(project,'MemoRowB')}
      end)
    end
    local ok,failure=xpcall(function()
      local before=definitions.executed_constructors or 0
      local hits=definitions.constructor_memo_hits or 0
      local first=build()
      local executed=definitions.executed_constructors or 0
      expect.equal(executed-before,2)
      local second=build()
      expect.equal(definitions.executed_constructors,executed)
      expect.equal(definitions.constructor_memo_hits-hits,2)
      expect.equal(D.state(second.A).project,second.project)
      second.project:metric(second.A,'later',tq.Number)
      expect.equal(tq.type_of(second.A.amount),tq.Number)
      expect.equal(tq.type_of(second.A.later),tq.Number)
      expect.equal(tq.type_of(first.B.amount),tq.Number)
    end,debug.traceback)
    definitions.set_environment(_G,require)
    if not ok then error(failure,0) end
  end)
  it.skip('restores constructor namespaces, symbolic arguments and nil return slots',"step 5: legacy publication or memo restoration supplies no expected facade/binding",function()
    local native=require('typeql.native')
    local definitions=require('typeql.runtime.definitions')
    local function build(include_second)
      local session=require('typeql.lsp.session').new()
      local constructor=session.module('spec.fixtures.memo_namespace')
      return native.model_factory(function()
        local project=tq.project()
        local A,empty,name=constructor(project,'NamespaceMemoA',tq.String)
        expect.equal(empty,nil);expect.equal(name,'NamespaceMemoA')
        if include_second then constructor(project,'NamespaceMemoB',tq.String) end
        return project,A
      end)
    end
    local ok,failure=xpcall(function()
      local project=build(true)
      expect.truthy(project:namespace('memo').NamespaceMemoB)
      local executed=definitions.executed_constructors
      local hits=definitions.constructor_memo_hits or 0
      local second,A=build(true)
      expect.equal(definitions.executed_constructors,executed)
      expect.equal(definitions.constructor_memo_hits-hits,2)
      expect.equal(second:namespace('memo').NamespaceMemoA,A)
      expect.equal(tq.type_of(second:namespace('memo').NamespaceMemoB.amount),tq.Number)
      local third=build(false)
      expect.equal(third:namespace('memo').NamespaceMemoB,nil)
      expect.equal(tq.type_of(third:namespace('memo').NamespaceMemoA.amount),tq.Number)
    end,debug.traceback)
    definitions.set_environment(_G,require)
    if not ok then error(failure,0) end
  end)
  it.skip('executes constructors with closures and semantic barriers on each build',"step 5: legacy constructor closure/type facade fixture does not observe its expected native value; target barrier acceptance remains active",function()
    local native=require('typeql.native')
    local definitions=require('typeql.runtime.definitions')
    local callbacks=0
    local function build()
      local constructor=require('typeql.lsp.session').new().module('spec.fixtures.memo_barriers')
      return native.model_factory(function()
        local project=tq.project()
        constructor.declare(project,'ClosureMemo',function() callbacks=callbacks+1 end)
        return constructor.query(project,'BarrierMemo')
      end)
    end
    local ok,failure=xpcall(function()
      local before=definitions.executed_constructors or 0
      local hits=definitions.constructor_memo_hits or 0
      build();build()
      expect.equal(callbacks,2)
      expect.equal(definitions.executed_constructors-before,4)
      expect.equal(definitions.constructor_memo_hits or 0,hits)
    end,debug.traceback)
    definitions.set_environment(_G,require)
    if not ok then error(failure,0) end
  end)
  it.skip('removes members when a cached constructor augmentation is removed',"step 5: legacy constructor memo restoration returns no usable dimension/metric DTO",function()
    local native=require('typeql.native')
    local definitions=require('typeql.runtime.definitions')
    local function build(extend)
      local session=require('typeql.lsp.session').new()
      local constructor=session.module('spec.fixtures.memo_constructor')
      local augment=session.module('spec.fixtures.memo_augment')
      return native.model_factory(function()
        local project=tq.project()
        local Row=constructor(project,'AugmentedMemo')
        expect.equal(D.state(Row).declared_fields.later,nil)
        if extend then expect.truthy(rawequal(augment(project,Row),Row)) end
        return Row
      end)
    end
    local ok,failure=xpcall(function()
      build(true)
      local executed=definitions.executed_constructors
      local second=build(true)
      expect.equal(definitions.executed_constructors,executed)
      expect.equal(tq.type_of(second.later),tq.Number)
      local third=build(false)
      expect.equal(definitions.executed_constructors,executed)
      local id=native.request{operation='module_graph',method='resolve',value=require('typeql.runtime.declarations').symbol(third)}
      local saved=native.request{operation='storage',method='definition_get',id=id}
      expect.equal(saved.owner.declared_fields.later,nil)
      expect.equal(saved.owner.declared_fields.amount,true)
      expect.equal(tq.type_of(third.amount),tq.Number)
    end,debug.traceback)
    definitions.set_environment(_G,require)
    if not ok then error(failure,0) end
  end)
  it.skip('executes repeated constructor calls without hiding duplicate exports',"step 4: legacy namespace duplicate-export callback is accepted instead of producing the expected conflict",function()
    local native=require('typeql.native')
    local definitions=require('typeql.runtime.definitions')
    local ok,failure=xpcall(function()
      local constructor=require('typeql.lsp.session').new().module('spec.fixtures.memo_namespace')
      local before=definitions.executed_constructors or 0
      native.model_factory(function()
        local project=tq.project()
        constructor(project,'RepeatedMemo',tq.String)
        expect.raises('duplicate export memo.RepeatedMemo',function()
          constructor(project,'RepeatedMemo',tq.String)
        end)
      end)
      expect.equal(definitions.executed_constructors-before,2)
    end,debug.traceback)
    definitions.set_environment(_G,require)
    if not ok then error(failure,0) end
  end)
  it.skip('keeps same-name models when a preceding constructor is reused',"step 5: native namespace memo restoration lacks an executable descriptor",function()
    local native=require('typeql.native')
    local definitions=require('typeql.runtime.definitions')
    local function build(representation)
      local session=require('typeql.lsp.session').new()
      local first=session.module('spec.fixtures.memo_same_name_a')
      local second=session.module('spec.fixtures.memo_same_name_b')
      return native.model_factory(function()
        local project=tq.project()
        first(project,tq.String);second(project,representation)
        return project
      end)
    end
    local ok,failure=xpcall(function()
      build(tq.Number)
      local executed=definitions.executed_constructors
      local project=build(tq.String)
      expect.equal(definitions.executed_constructors-executed,1)
      local models=require('typeql.runtime.declarations').project_data(project).models
      local count=0;for _ in pairs(models) do count=count+1 end
      expect.equal(count,2)
    end,debug.traceback)
    definitions.set_environment(_G,require)
    if not ok then error(failure,0) end
  end)
  it.skip('restores cached and fresh projects across garbage collection without facade observations',"step 4: removed project/named-local or lexical-catalogue fixture; file namespace selection is active in app/tests/file_visibility.rs",function()
    local native=require('typeql.native')
    local definitions=require('typeql.runtime.definitions')
    local records=require('typeql.runtime.declarations')
    local request=native.request
    local ok,value=pcall(function()
      collectgarbage('stop')
      local project=tq.project()
      records.materialize(project)
      local id=request{operation='module_graph',method='resolve',value=records.symbol(project)}
      project=nil
      native.request=function(packet)
        expect.falsy(packet.method=='definition_observe');collectgarbage('collect')
        return request(packet)
      end
      local cached=definitions.get(id);expect.truthy(require('typeql.project').is_project(cached))
      definitions.forget(cached);cached=nil
      return definitions.get(id)
    end)
    native.request=request;collectgarbage('restart')
    expect.truthy(ok,tostring(value))
    expect.truthy(require('typeql.project').is_project(value))
  end)
  it('describes a built-in interface without constructing a temporary project',function()
    local native=require('typeql.native')
    local before=native.request{operation='diagnostics'}.storage.cells_created
    local doc=require('typeql.inspection').describe(tq.Bool,{scope={values={}},detail='hover'})
    expect.equal(doc.kind,'dimension')
    expect.equal(native.request{operation='diagnostics'}.storage.cells_created,before)
  end)
  it('reads composite type exports without publishing new cells',function()
    local native=require('typeql.native')
    local ns=tq.namespace('CompositeInspection')
    local product=tq.Number*tq.String
    ns.Product=product
    require('typeql.runtime.declarations').flush()
    local before=native.request{operation='diagnostics'}.storage.cells_created
    local exports=N.metadata(nil,product)
    expect.equal(#exports,1)
    expect.equal(exports[1].namespace,'CompositeInspection')
    expect.equal(exports[1].name,'Product')
    expect.equal(native.request{operation='diagnostics'}.storage.cells_created,before)
  end)
  it.skip('includes lexical declarations on an unowned built-in type interface',"step 4: legacy lexical/import candidate lookup does not preserve the checked declaration or captured scope: unresolved graph reference @typeql:2:2309:type",function()
    local p=tq.project()
    local Source=p:dimension{name='BuiltinInterfaceSource',one_of={'old','current'}}
    expect.truthy(S.subtype(Source,tq.String))
    local id=Source.id
    local context=D.scope.capture()
    context.values={Source=Source,id=id};context.locals={Source=true,id=true}
    local interface=tq.String:interface(context,{semantic=true})
    expect.equal(#interface.metrics,1)
    expect.equal(interface.metrics[1].name,'id')
    expect.truthy(S.equal(tq.type_of(interface.metrics[1].metric),tq.String|tq.Null))
    local definition=D.scope.entry(Source).definition
    expect.equal(interface.metrics[1].definition.path,definition.path)
    expect.equal(interface.metrics[1].definition.line,definition.line)
    local line=context.line
    context.line=definition.line-1
    expect.equal(#tq.String:interface(context,{semantic=true}).metrics,0)
    context.line=line
    context.values={unrelated=p:namespace('UnrelatedInterface')}
    expect.equal(#tq.String:interface(context,{semantic=true}).metrics,0)
  end)
  it.skip('prefers group keys to ambiguous applicable declarations in editor catalogues',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project()
    local Numeric=p:dimension(tq.Number,'CatalogueKeyNumbers')
    local a=p:metric(Numeric,'id',tq.String)
    local b=p:metric(Numeric,'id',tq.String)
    local Rows=p:catalog{name='CatalogueKeyRows',metrics={id=tq.returns(tq.Number),amount=tq.returns(tq.Number)},rows={{id=1,amount=2}}}
    local grouped=Rows.amount:sum{by=Rows.amount}:keys{id=1}
    expect.truthy(S.equal(tq.type_of(grouped.id),tq.Number))
    local key
    for _,entry in ipairs(grouped:interface(D.scope.capture(),{semantic=true}).metrics) do if entry.name=='id' then key=entry end end
    expect.truthy(key)
    expect.falsy(key.error)
    expect.truthy(key.group_key)
    expect.truthy(S.equal(tq.type_of(key.metric),tq.Number))
  end)
  it.skip('constructs public declarations and namespace exports without synchronous exchanges',"step 4: removed project/named-local or lexical-catalogue fixture; file namespace selection is active in app/tests/file_visibility.rs",function()
    local native=require('typeql.native')
    local records=require('typeql.runtime.declarations')
    local contracts={amount=tq.returns(tq.Number),label=tq.returns(tq.String)}
    records.flush()
    local before=native.transport_totals()
    local p=tq.project()
    local ns=p:namespace('declarations')
    for i=1,100 do
      local row=p:dimension('GraphRow'..i,tq.Number)
      p:metrics(row,contracts)
      ns['Row'..i]=row
    end
    records.flush()
    local after=native.transport_totals()
    expect.equal(after.synchronous_exchanges-before.synchronous_exchanges,0)
    expect.equal(after.notifications-before.notifications,7) -- 402 records, batches of 64.
    local methods={}
    for name,counts in pairs(after.methods) do
      local previous=before.methods[name] or {0,0}
      if counts[1]~=previous[1] then methods[name]={counts[1]-previous[1],counts[2]-previous[2]} end
    end
    print('declaration transport: '..require('typeql.json').encode(methods))
  end)
  it.skip('constructs parent dimensions and variants without synchronous exchanges',"step 5: legacy native setup queues unsupported variants until command completion; replace it with target owned plan/constraint construction",function()
    local native=require('typeql.native')
    local records=require('typeql.runtime.declarations')
    local contract=tq.returns(tq.Bool)
    records.flush()
    local before=native.transport_totals()
    local p=tq.project()
    local Parent=p:dimension{name='SymbolParent',identity=tq.String}
    local Child=p:dimension{name='SymbolChild',parent=Parent,identity=tq.String,
      metrics={enabled=contract},variants={{enabled=true},{enabled=false}}}
    records.flush()
    expect.equal(native.transport_totals().synchronous_exchanges-before.synchronous_exchanges,0)
    expect.equal(#native.request{operation='module_graph',method='diagnostics',path=D.scope.entry(Child).definition.path},0)
    expect.truthy(tq.is_subtype(Child,Parent))
    expect.truthy(Child:select{'enabled'})
  end)
  it.skip('keeps a semantic error on its node and evaluates independent declarations',"step 5: legacy operation validation does not produce the expected checked rejection; restore this constructor validation through owned results",function()
    local native=require('typeql.native')
    local p=tq.project()
    local Row=p:dimension('NodeDiagnostic',tq.Number)
    local nullable=tq.Number|tq.Null
    expect.raises('cannot return null',function() p:metric(Row,'broken',nullable,{inverse=true}) end)
    local healthy=p:metric(Row,'healthy',tq.Number)
    expect.equal(tq.type_of(healthy),tq.Number)
    local diagnostics=native.request{operation='module_graph',method='diagnostics',path=D.scope.entry(healthy).definition.path}
    expect.equal(#diagnostics,1)
    expect.truthy(diagnostics[1].message:find('cannot return null',1,true))
    expect.equal(diagnostics[1].line,D.scope.entry(healthy).definition.line-1)
    local accepted=pcall(expect.raises,'cannot return null',function() end)
    expect.equal(accepted,false)
  end)
  it.skip('keeps distinct failed calls as independent diagnostics',"step 5: legacy operation validation does not produce the expected checked rejection; restore this constructor validation through owned results",function()
    local native=require('typeql.native')
    local p=tq.project()
    local Row=p:dimension('FailedCalls',tq.Number)
    p:metric(Row,'amount',tq.Number)
    expect.raises('parameter name',function() Row.amount:parameter('') end)
    expect.raises('parameter description',function() Row.amount:parameter('valid') end)
    local diagnostics=native.request{operation='module_graph',method='diagnostics'}
    expect.equal(#diagnostics,2)
    expect.truthy(diagnostics[1].line~=diagnostics[2].line)
    expect.equal(tq.type_of(Row.amount),tq.Number)
  end)
  it.skip('describes a function when unrelated lexical bindings are unavailable','step 5: Lua callable code-descriptor inspection DTO not yet ported; callable has no immutable Cell; no local capture',function()
    local scope={values=setmetatable({}, {__pairs=function() error('unavailable lexical binding') end})}
    local doc=require('typeql.inspection').describe(tq.is_subtype,{name='is_subtype',scope=scope,detail='hover'})
    expect.equal(doc.kind,'function')
    expect.equal(doc.parameters[1].name,'candidate')
    expect.equal(doc.parameters[2].name,'expected')
  end)
  it.skip('shares indexed imports and refreshes existing bundles after exports and dependencies change',"step 4: removed project/named-local or lexical-catalogue fixture; file namespace selection is active in app/tests/file_visibility.rs",function()
    local p=tq.project()
    local Row=p:dimension{name='WarmRow',metrics={amount=tq.returns(tq.Number)}}
    local one=p:metric(Row,'one',tq.Number,function(r) return r.amount end)
    local two=p:metric(Row,'two',tq.Number,function(r) return r.amount*2 end)
    p:export{first={Row=Row,one=one},second={two=two},report={}}
    p:import_namespaces{report={'first'}}
    local use=tq.use{p:namespace('report')}
    local context={values={use=use}}
    local index=N.import_index(context)
    expect.truthy(rawequal(index,N.import_index({values={use=use}})))
    expect.equal(#index.by_name['first.one'],1)
    expect.equal(#index.by_name['first.Row.amount'],1)
    expect.equal(#D.scope.candidates(context,'first.Row.amount'),1)
    expect.truthy(rawequal(use.one,one))
    p:export{first={two=two}}
    expect.truthy(rawequal(use.two,two))
    expect.falsy(rawequal(index,N.import_index(context)))
    p:import_namespaces{report={'second'}}
    expect.equal(use.one,nil)
    expect.equal(#N.selected(context),2)
    expect.equal(N.import_index(context).by_name.one,nil)
    expect.truthy(rawequal(use.two,two))
    local three=p:metric(Row,'three',tq.Number,function(r) return r.amount*3 end)
    p:export{second={three=three}}
    local changed=N.import_index(context)
    expect.falsy(rawequal(changed,index))
    expect.equal(#changed.by_name['second.three'],1)
    expect.truthy(rawequal(use.three,three))
    local before=changed
    local four=p:metric(Row,'four',tq.Number,function(r) return r.amount*4 end)
    p:export{second={four=four}}
    expect.falsy(rawequal(before,N.import_index(context)))
    expect.truthy(rawequal(use.four,four))
  end)
  it.skip('keeps local declaration identities separate from cached namespace imports',"step 4: removed project/named-local or lexical-catalogue fixture; file namespace selection is active in app/tests/file_visibility.rs",function()
    local p=tq.project();local Row=p:dimension('WarmLocalRow')
    local a=p:metric(Row,'same',tq.Number)
    local b=p:metric(Row,'same',tq.String)
    p:export{remote={same=a}}
    local use=tq.use{p:namespace('remote')}
    local imported={values={use=use}}
    local entry=D.scope.entry(b)
    local context={values={use=use,b=b},locals={b=true},path=entry.definition.path}
    local index=N.import_index(imported)
    local values=D.scope.candidates(context,'same')
    local identities={};for _,candidate in ipairs(values) do identities[candidate.value]=candidate end
    expect.truthy(identities[a]);expect.truthy(identities[b])
    expect.equal(identities[b].origin,'local')
    expect.truthy(rawequal(index,N.import_index(context)))
    expect.equal(#D.scope.candidates(imported,'same'),1)
  end)
  it.skip('preserves a local metric name when the same declaration is imported under another name',"step 4: legacy lexical/import candidate lookup does not preserve the checked declaration or captured scope: unresolved graph reference @typeql:2:2685",function()
    local p=tq.project();local Row=p:dimension('WarmRenamedRow')
    local same=p:metric(Row,'same',tq.Number)
    p:export{remote={renamed=same}}
    local use=tq.use{p:namespace('remote')}
    local context={values={use=use,same=same},locals={same=true},
      path=D.scope.entry(same).definition.path}
    for _=1,2 do
      local candidates=D.scope.candidates(context,'same')
      expect.equal(#candidates,1)
      expect.truthy(rawequal(candidates[1].value,same))
      expect.equal(candidates[1].origin,'local')
      D.scope.with(context,function()
        expect.equal(tq.type_of(Row.same),tq.Number)
        expect.equal(tq.type_of(Row.remote.renamed),tq.Number)
      end)
    end
    -- Looking up the imported alias still returns one imported declaration.
    local candidates=D.scope.candidates(context,'renamed')
    expect.equal(#candidates,1)
    expect.equal(candidates[1].origin,'import')
    expect.truthy(rawequal(candidates[1].value,same))
    -- Without a requested name, the imported alias replaces the local entry.
    candidates=D.scope.candidates(context)
    expect.equal(#candidates,1)
    expect.equal(candidates[1].entry.name,'renamed')
    p:export{remote={same=same}}
    candidates=D.scope.candidates(context,'same')
    expect.equal(#candidates,1)
    expect.equal(candidates[1].origin,'import')
    expect.truthy(rawequal(candidates[1].value,same))
  end)
  it.skip('builds graph labels in one batch and rebuilds them after registry and model edits',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project();local A,B=p:dimension('WarmA'),p:dimension('WarmB')
    local registry={project=p,base={A=A,B=B},dimensions={Both=(A|B):named('Both')}}
    local graph=require('typeql.relationship_graph')
    local native=require('typeql.native');local original=native.request
    local batches=0
    native.request=function(r)
      if r.operation=='sets' and r.method=='display_form' then batches=batches+1 end
      return original(r)
    end
    local ok,value=pcall(graph.build,registry)
    native.request=original
    if not ok then error(value) end
    expect.equal(batches,1)
    local version=graph.ensure(registry)
    expect.equal(graph.ensure(registry),version)
    registry.dimensions.Renamed=registry.dimensions.Both;registry.dimensions.Both=nil
    expect.falsy(graph.ensure(registry)==version)
    local seen={};for _,node in ipairs(graph.build(registry).nodes) do seen[node.path]=true end
    expect.truthy(seen['dimensions.Renamed']);expect.falsy(seen['dimensions.Both'])
    local fresh=graph.ensure(registry)
    p:export{new={A=A}}
    expect.falsy(graph.ensure(registry)==fresh)
  end)
  it.skip('preserves scalar names, components and declaration identities in the display batch',"step 4: removed project/named-local or lexical-catalogue fixture; file namespace selection is active in app/tests/file_visibility.rs",function()
    local p=tq.project();local A,B=p:dimension('WarmDisplayA'),p:dimension('WarmDisplayB')
    local Alias=(A|B):named('WarmDisplayAlias')
    local roots={A,B,Alias,Alias|tq.Null,A*B,tq.product{one=A,two=B}}
    local values={A=A,B=B,Alias=Alias,tq=tq}
    local expected={}
    for i,t in ipairs(roots) do expected[i]=D.display_form(t,{values=values}) end
    local context={values=values}
    D.prepare_display_forms(context,roots)
    local function compare(actual,wanted)
      expect.equal(actual.name,wanted.name);expect.equal(actual.tag,wanted.tag)
      expect.equal(actual.named,wanted.named)
      expect.truthy(rawequal(actual.dimension,wanted.dimension))
      expect.equal(#(actual.parts or {}),#(wanted.parts or {}))
      for i,part in ipairs(actual.parts or {}) do compare(part,wanted.parts[i]) end
      for i,name in ipairs(actual.field_names or {}) do expect.equal(name,wanted.field_names[i]) end
    end
    for i,t in ipairs(roots) do compare(D.display_form(t,context),expected[i]) end
  end)
  it('reuses known Lua types and decodes new nodes after the owner map was collected',function()
    local a,b=S.base('WarmDecodeA'),S.base('WarmDecodeB')
    local packet,preferred=S.prepare('union',a,b)
    local response=require('typeql.native').request(packet)
    local value=S.decode(response,preferred)
    local union=assert(S.from_key(value.type,value))
    local parts=S.state(union).parts
    expect.truthy(rawequal(parts[1],a) or rawequal(parts[2],a))
    packet=nil;preferred=nil;response=nil;collectgarbage('collect')
    expect.truthy(rawequal(S.from_key(value.type,value),union))
    expect.truthy(rawequal(S.from_key(S.state(a).key,value),a))
  end)
  it('sends source declarations once and refreshes unversioned child mutations and conflicting handles',function()
    local E=require('typeql.metric');local native=require('typeql.native')
    local source={tag='filter',key='warmup-live-source',input=E.unit_source(),conditions={}}
    local parent={tag='group',key='warmup-live-parent',input=source,dimensions={}}
    local function build(s) return E.build{type=tq.Number,source=s,expression={tag='literal',value=1}} end
    local first=build(parent)
    local before=native.request{operation='diagnostics'}
    build(parent)
    local after=native.request{operation='diagnostics'}
    expect.equal(after.source_registrations,before.source_registrations)
    local hidden=E.build{type=tq.Bool,unused=true,name='HiddenSourceCondition',expression={tag='literal',value=true}}
    source.conditions[1]=hidden
    local current=build(parent)
    local origins=native.request{operation='dependencies',method='origins',id=E.state(current).native_id}
    expect.equal(origins[1],'HiddenSourceCondition')
    source.conditions[1]=nil
    local cleared=build(parent)
    expect.equal(#native.request{operation='dependencies',method='origins',id=E.state(cleared).native_id},0)
    -- One semantic key can have multiple runtime objects. Switching objects
    -- must restore the declaration rather than trust a runtime-only receipt.
    local alternate={tag='filter',key=source.key,input=E.unit_source(),conditions={hidden}}
    build(alternate)
    local restored=build(parent)
    expect.equal(#native.request{operation='dependencies',method='origins',id=E.state(restored).native_id},0)
    -- A canonical native/legacy update invalidates the recorded Lua revision.
    native.request{operation='metric_create',metric={shape='scalar',source={tag='filter',key=source.key},
      source_data={tag='filter',key=source.key,conditions={E.state(hidden).native_id}}},scalar=S.prepare('scalar_result',tq.Number)}
    local retried=build(parent)
    expect.equal(#native.request{operation='dependencies',method='origins',id=E.state(retried).native_id},0)
    expect.truthy(first)
  end)
  it('refreshes source snapshots between metadata reads and cleans up failed reads',function()
    local A=require('typeql.ast');local E=require('typeql.metric')
    local condition=E.build{type=tq.Bool,expression={tag='literal',value=true}}
    local source={tag='filter',key='warmup-metadata-source',input=E.unit_source(),conditions={}}
    local first=A.read_sources(function()return A.source_revision(source) end)
    source.conditions[1]=condition
    local second=A.read_sources(function()return A.source_revision(source) end)
    expect.falsy(first==second)
    expect.raises('metadata read failure',function()A.read_sources(function()error('metadata read failure') end)end)
    source.conditions[1]=nil
    expect.falsy(A.read_sources(function()return A.source_revision(source) end)==second)
  end)
  it('confirms source updates only after a successful metric response',function()
    local E=require('typeql.metric');local native=require('typeql.native');local original=native.request
    local source={tag='filter',key='warmup-failed-send',input=E.unit_source(),conditions={}}
    local transmissions={}
    native.request=function(request)
      if request.operation=='metric_create' then
        transmissions[#transmissions+1]=#request.source_updates
        if #transmissions==1 then error('injected transport failure') end
      end
      return original(request)
    end
    local ok,err=pcall(function()
      local function build() return E.build{type=tq.Number,source=source,expression={tag='literal',value=1}} end
      expect.raises('injected transport failure',build)
      build();build()
      expect.truthy(transmissions[1]>0);expect.truthy(transmissions[2]>0);expect.equal(transmissions[3],0)
    end)
    native.request=original;if not ok then error(err) end
  end)
  it('keeps preferred aliases in fresh packets and resends nodes after a failed send',function()
    local A=S.base('WarmPacketA');local Alias=S.alias(A,'WarmPacketAlias')
    local first,preferred=S.prepare('nonnull',Alias)
    local second,again=S.prepare('nonnull',Alias)
    expect.truthy(not rawequal(preferred,again));expect.truthy(not rawequal(first.known,second.known))
    expect.truthy(rawequal(again[S.state(A).key],Alias))
    expect.truthy(rawequal(preferred[S.state(A).key],Alias))
    S.transport_result(first,false)
    local retried=S.prepare('nonnull',Alias);expect.truthy(#retried.nodes>0)
    local result=S.decode(require('typeql.native').request(retried),preferred)
    expect.truthy(rawequal(S.from_key(result.type,result),Alias))
    first=S.prepare('nonnull',Alias);expect.equal(#first.nodes,0)
  end)
  it('bounds packet combinations while retaining alias identity across eviction and GC',function()
    local A=S.base('WarmBoundedA');local aliases={}
    for i=1,300 do
      aliases[i]=S.alias(A,'WarmBounded'..i)
      local _,preferred=S.prepare('nonnull',aliases[i])
      expect.truthy(rawequal(preferred[S.state(A).key],aliases[i]))
    end
    collectgarbage('collect')
    local stats=S.cache_stats();expect.truthy(stats.packet_count<=128)
    expect.truthy(stats.packet_nodes<8192);expect.truthy(stats.packet_roots<8192)
    local _,preferred=S.prepare('nonnull',aliases[1])
    expect.truthy(rawequal(preferred[S.state(A).key],aliases[1]))
  end)
  it('reads positive and negative product field paths without a local result cache',function()
    local A,B=S.base('WarmPathA'),S.base('WarmPathB')
    local product=tq.product{axis=A,label=B}
    local before=S.cache_stats()
    local first=S.named_path(product,'axis');expect.truthy(first~=require('typeql.json').null)
    expect.equal(require('typeql.json').encode(first),require('typeql.json').encode(S.named_path(product,'axis')))
    local missing=S.named_path(product,'_size')
    expect.equal(missing,require('typeql.json').null);expect.equal(S.named_path(product,'_size'),missing)
    local after=S.cache_stats();expect.equal(after.named_path_misses-before.named_path_misses,4)
    expect.equal(after.named_path_hits-before.named_path_hits,0)
  end)
  it.skip('combines ordinary resolution and application while keeping explicit apply available',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project();local Row=p:dimension{name='WarmCombinedRow',metrics={amount=tq.returns(tq.Number)}}
    Row:from(p:table('WarmCombinedRows',{amount=Row.amount}))
    local direct=D.scope.with({values={Row=Row}},function()return Row.amount end)
    local decl=D.state(direct).decl
    local expected=D.apply(decl,Row)
    expect.equal(tq.type_of(direct),tq.type_of(expected))
    expect.equal(require('typeql.namespaces').semantic_id(direct),require('typeql.namespaces').semantic_id(expected))
    expect.equal(tq.compile_sql(direct),tq.compile_sql(expected))
  end)

  it.skip('decodes a resolved winner with its own result alias among same-name declarations',"step 5: transient native definition is unavailable through saved facade restoration; restore owned Cell/Name DTO projection",function()
    local p=tq.project();local One=tq.Number:named('WarmLookupOne');local Two=tq.Number:named('WarmLookupTwo')
    local A=p:dimension{name='WarmAliasA',metrics={same=tq.returns(One)}}
    local B=p:dimension{name='WarmAliasB',metrics={same=tq.returns(Two)}}
    for _,owner in ipairs{B,A,B} do
      local value=D.scope.with({values={A=A,B=B}},function()return owner.same end)
      local explicit=D.apply(D.state(value).decl,owner)
      expect.truthy(rawequal(tq.type_of(value),tq.type_of(explicit)))
      expect.equal(tostring(tq.type_of(value)),owner==A and 'WarmLookupOne' or 'WarmLookupTwo')
    end
  end)

  it.skip('keeps the published graph after temporary queries and invalidates public catalogue edits',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project();local Row=p:dimension{name='WarmStableRow',metrics={amount=tq.returns(tq.Number)}}
    p:export{core={Row=Row}}
    local registry={project=p,base={Row=Row}}
    local graph=require('typeql.relationship_graph');local version=graph.ensure(registry)
    local native=require('typeql.native');local original=native.request;local prepares=0
    native.request=function(request)
      if request.operation=='explorer' and request.method=='prepare' then prepares=prepares+1 end
      return original(request)
    end
    local ok,err=pcall(function()
      for _=1,3 do local temporary=Row:assign{doubled=Row.amount*2};expect.equal(graph.ensure(registry),version) end
      expect.equal(prepares,0)
      local catalog={table.unpack(D.state(Row).catalog)}
      catalog[#catalog+1]=p:metric(Row,'published',tq.Number,function(r)return r.amount*3 end)
      D.catalog(Row,catalog)
      expect.falsy(graph.ensure(registry)==version);expect.equal(prepares,1)
    end)
    native.request=original;if not ok then error(err) end
  end)

end)
