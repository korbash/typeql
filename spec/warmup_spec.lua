local tq=require('typeql')
local D=require('typeql.dimensions.core')
local N=require('typeql.namespaces')
local S=D.sets
local expect=require('spec.native_support')
tq.use('WarmErrorScope')
tq.use('WarmFailedFileScope')
describe('Warmup caches',function()
  it('keeps an ordered tuple typed through a batch of public declarations',function()
    local ns=tq.namespace('TypedTupleBatch')
    ns.Row=tq.dimension(tq.Number)
    local Row=ns.Row.with_namespace(ns)
    Row:declare('value',tq.Number)
    local last
    for i=1,80 do last=tq.tuple(Row.value,i) end
    expect.truthy(S.subtype(tq.type_of(last),tq.Number*tq.Number))
  end)
  local function scoped_construction_errors()
    local ns=tq.namespace('WarmErrorScope')
    ns.Row=tq.dimension(tq.Number)
    ns.Row.with_namespace(ns):declare('text',tq.String)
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
  it('reads a metric type after scoped construction errors',function()
    local Row=scoped_construction_errors()
    expect.equal(tq.type_of(Row.text),tq.String)
  end)
  it('records physical representations and one explicit decoder call without barriers',function()
    local native=require('typeql.native')
    local ns=tq.file_namespace('reverse_builder_item')
    local dimension=tq.dimension(tq.String)
    ns.Item=dimension
    local Item=dimension.with_namespace(ns)
    Item:declare('id',tq.String,{inverse=true})
    Item:declare('amount',tq.Number)
    local before=native.transport_totals().construction_barriers
    local calls=0
    native.construction_scope(function()
      local view=dimension.with_namespace(tq.file_namespace('physical_columns'))
      view.public_id=Item.id
      view.amount_cents=Item.amount*100
      local source=view:materialized_as{database='fixture',table='reverse_builder'}
      Item:from({source=source},function(reads)
        calls=calls+1
        local raw=reads.source.with_namespace(source.columns)
        local out=reads.source.with_namespace(tq.file_namespace('reverse_builder_output'))
        out.id=raw.public_id
        out.amount=raw.amount_cents/100
        return out
      end,{identity='id'})
    end)
    expect.equal(native.transport_totals().construction_barriers,before)
    expect.equal(calls,1)
    local sql=tq.compile_sql(Item)
    expect.contains(sql,'"fixture"."reverse_builder"')
    expect.contains(sql,'"PUBLIC_ID"')
    expect.contains(sql,' / 100')
  end)
  it('preserves conversion arguments from symbolic calls in compiled SQL',function()
    local native=require('typeql.native')
    local ns=tq.file_namespace('converted_inputs')
    ns.Row=tq.dimension(tq.Number)
    local Row=ns.Row.with_namespace(ns)
    Row:declare('id',tq.Number,{inverse=true})
    Row:declare('amount',tq.Number)
    Row:declare('text',tq.String)
    Row:declare('stamp',tq.Time)
    Row:declare('clock',tq.TimeOfDay)
    Row:declare('year',tq.Year)
    require('spec.saved_support').bind(Row,{'id','amount','text','stamp','clock','year'},'converted_inputs')
    local before=native.transport_totals().construction_barriers
    local converted=native.construction_scope(function()
      local out=Row.with_namespace(tq.file_namespace('converted_outputs'))
      out.rounded=Row.amount:round(2)
      out.epoch=Row.amount:to_datetime{unit='millisecond'}
      out.parsed=Row.text:to_datetime{format='YYYY-MM-DD'}
      out.numeric=Row.text:to_number('999.99')
      out.has_text=Row.text:contains('needle')
      out.elapsed=Row.stamp:diff(Row.stamp,{unit='hour'})
      out.zone=Row.stamp:to_timezone('UTC')
      out.hour=Row.clock:to_hour()
      out.year_number=Row.year:to_number()
      return out
    end)
    expect.equal(native.transport_totals().construction_barriers,before)
    local compiled=tq.compile(converted)
    expect.equal(#compiled.inspection.columns,9)
    for _,literal in ipairs{'1000','YYYY-MM-DD','999.99','needle','hour','UTC'} do
      expect.contains(compiled.sql,literal)
    end
  end)
  it('publishes callable metadata without capturing Lua upvalue values',function()
    local definitions=require('typeql.runtime.definitions')
    local base=17
    local callback=function(amount) return base+amount end
    local getupvalue,getlocal=debug.getupvalue,debug.getlocal
    debug.getupvalue=function() error('runtime upvalues must not be read') end
    debug.getlocal=function(fn,index)
      assert(type(fn)=='function','runtime stack locals must not be read')
      return getlocal(fn,index)
    end
    local ok,export=pcall(definitions.declare_namespace_function,'CaptureFree','callback',callback)
    debug.getupvalue=getupvalue;debug.getlocal=getlocal
    expect.truthy(ok,tostring(export))
    local saved=export.code
    expect.equal(saved.parameters[1],'amount')
    expect.equal(saved.upvalues,nil);expect.equal(saved.captures,nil);expect.equal(saved.literals,nil)
    expect.equal(callback(3),20)
  end)
  it('keeps failed namespace expressions separate from valid file bindings',function()
    local ns=tq.namespace('WarmFailedFileScope')
    ns.CaptureRow=tq.dimension(tq.Number)
    ns.CaptureRow.with_namespace(ns):declare('capture_text',tq.String)
    local text=ns.CaptureRow.capture_text
    expect.equal(tq.type_of(text),tq.String)
    expect.raises('no metric sub',function() ns.capture_broken=text.sub end)
    expect.equal(tq.type_of(ns.CaptureRow.capture_text),tq.String)
  end)
  -- 5.1 disposition: keeps finite set identity fields inside their population.
  -- Saved catalog SQL behavior is active in declarations_api; removed data-read,
  -- p:values or inferred-from-rows constructors are not a second public API.

  it('records set operators and product projections without synchronous exchanges',function()
    local native=require('typeql.native')
    local records=require('typeql.runtime.declarations')
    records.flush()
    local before=native.transport_totals()
    local ns=tq.namespace('WarmSetSyntax')
    ns.A=tq.dimension(tq.Number)
    ns.B=tq.dimension(tq.Number)
    local A,B=ns.A,ns.B
    ns.Population=A|B
    local Population=ns.Population.with_namespace(ns)
    Population:declare('optional',tq.String| nil)
    Population:declare('pair',tq.product{number=tq.Number,text=tq.String})
    local product=A*B
    local first=product.left
    records.flush()
    local after=native.transport_totals()
    expect.equal(after.synchronous_exchanges-before.synchronous_exchanges,0)
    expect.equal(after.notifications-before.notifications,1)
    expect.truthy(tq.is_subtype(tq.type_of(first),A))
    expect.truthy(tq.is_subtype(A,Population))
  end)
  it('records nested formula operators and dotted reads in one notification',function()
    local native=require('typeql.native')
    local records=require('typeql.runtime.declarations')
    local ns=tq.file_namespace('symbolic_formula')
    local dimension=tq.dimension(tq.Number)
    ns.Row=dimension
    local Row=dimension.with_namespace(ns)
    Row:declare('amount',tq.Number)
    records.flush()
    local before=native.transport_totals()
    local applied=native.construction_scope(function()
      Row.calculation=-(Row.amount*2+1)
      local selected=Row.calculation
      records.flush()
      return selected
    end)
    local after=native.transport_totals()
    expect.equal(after.synchronous_exchanges-before.synchronous_exchanges,0)
    expect.equal(after.notifications-before.notifications,1)
    expect.equal(tq.type_of(applied),tq.Number)
  end)
  it('executes repeated constructor calls without hiding duplicate exports',function()
    local ns=tq.namespace('RepeatedConstructor')
    local function constructor(name)
      ns[name]=tq.dimension(tq.String)
      return ns[name]
    end
    constructor('Item')
    expect.raises('duplicate export RepeatedConstructor.Item',function() constructor('Item') end)
    constructor('Other')
    expect.falsy(S.equal(ns.Item,ns.Other))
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
  it('constructs public declarations and namespace exports without synchronous exchanges',function()
    local native=require('typeql.native')
    local records=require('typeql.runtime.declarations')
    records.flush()
    local before=native.transport_totals()
    local ns=tq.namespace('TransportDeclarations')
    for i=1,100 do
      ns['Row'..i]=tq.dimension(tq.Number)
      local row=ns['Row'..i].with_namespace(ns)
      row:declare('amount',tq.Number)
      row:declare('label',tq.String)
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
  it('constructs exact parent dimensions without synchronous exchanges',function()
    local native=require('typeql.native')
    local records=require('typeql.runtime.declarations')
    records.flush()
    local before=native.transport_totals()
    local ns=tq.namespace('WarmParent')
    ns.Parent=tq.dimension(tq.String)
    ns.Child=tq.dimension(tq.String,{parent=ns.Parent})
    ns.Child.with_namespace(ns):declare('enabled',tq.Bool)
    records.flush()
    expect.equal(native.transport_totals().synchronous_exchanges-before.synchronous_exchanges,0)
    expect.truthy(tq.is_subtype(ns.Child,ns.Parent))
  end)
  it('describes a function when unrelated lexical bindings are unavailable',function()
    local scope={values=setmetatable({}, {__pairs=function() error('unavailable lexical binding') end})}
    local doc=require('typeql.inspection').describe(tq.is_subtype,{name='is_subtype',scope=scope,detail='hover'})
    expect.equal(doc.kind,'function')
    expect.equal(doc.parameters[1].name,'candidate')
    expect.equal(doc.parameters[2].name,'expected')
    expect.equal(#doc.exports,0)

    local namespace=tq.namespace('CallableInspection')
    local function add(left,right) return left+right end
    namespace.add=add
    namespace.also_add=add
    local callable=require('typeql.inspection').describe(namespace.also_add,{name='also_add',scope=scope,detail='hover'})
    expect.equal(callable.parameters[1].name,'left')
    expect.equal(callable.parameters[2].name,'right')
    expect.equal(#callable.exports,2)
    local names={};for _,export in ipairs(callable.exports) do names[export.name]=export.namespace end
    expect.equal(names.add,'CallableInspection')
    expect.equal(names.also_add,'CallableInspection')
  end)
  it('preserves scalar names, components and declaration identities in the display batch',function()
    local ns=tq.namespace('WarmDisplay')
    ns.A=tq.dimension();ns.B=tq.dimension()
    local A,B=ns.A,ns.B
    ns.Alias=A|B
    local Alias=ns.Alias
    local roots={A,B,Alias,Alias| nil,A*B,tq.product{one=A,two=B}}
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
  it('retains caller-local display aliases for the same static type',function()
    local A=S.base('WarmAliasBase')
    local First=S.alias(A,'WarmFirstAlias')
    local Second=S.alias(A,'WarmSecondAlias')
    for _,alias in ipairs{First,Second,First} do
      local request,preferred=S.prepare('nonnull',alias)
      expect.truthy(rawequal(preferred[S.state(A).key],alias))
      local result=S.decode(require('typeql.native').request(request),preferred)
      expect.truthy(rawequal(S.from_key(result.type,result),alias))
    end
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



end)
