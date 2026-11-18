-- Syntax records only. Native projections are read by the remaining expression
-- adapters; declaration construction itself never waits for the engine.
local N=require('typeql.native')
local J=require('typeql.json')
local M={}
local records=J.array()
local builtin_context=false
local builtins
local sequence=0
local unbound=setmetatable({}, {__mode='k'})
local error_scopes={}
function M.error_scope()
  local references=J.array();error_scopes[#error_scopes+1]=references
  return function() assert(error_scopes[#error_scopes]==references);table.remove(error_scopes);return references end
end
local symbols=setmetatable({}, {__mode='k'})
local objects=setmetatable({}, {__mode='v'})
local function remember(value,ref) symbols[value]=ref;objects[ref]=value end
local materializing=setmetatable({}, {__mode='k'})
local materialized=setmetatable({}, {__mode='k'})
local raw_results=setmetatable({}, {__mode='k'})
local generation=N.reference_generation()
function M.begin_request()
  local current=N.reference_generation()
  if current~=generation then generation=current;symbols=setmetatable({}, {__mode='k'}) end
  objects=setmetatable({}, {__mode='v'})
  materialized=setmetatable({}, {__mode='k'})
  materializing=setmetatable({}, {__mode='k'})
  raw_results=setmetatable({}, {__mode='k'})
end
local token=N.node_reference
local function location(value)
  value=value or require('typeql.dimensions.scope').location()
  return {path=value.path,line=value.line}
end
local function append(record)
  local references=error_scopes[#error_scopes]
  if record.ref and references then references[#references+1]=record.ref end
  sequence=sequence+1;record.sequence=sequence
  records[#records+1]=record
  if #records>=64 then M.flush() end
end
function M.discard_pending() records=J.array();builtin_context=false end
function M.flush()
  if #records==0 then return end
  local batch=records;records=J.array()
  local sdk=builtin_context and builtins(true) or nil;builtin_context=false
  N.emit{operation='module_graph',method='append',records=batch,builtin_context=sdk}
end
function M.symbol(value) return symbols[value] end
function M.record(ref) return objects[ref] end
function M.reference(value,slot)
  if value==nil then return nil end
  value=require("typeql.dimensions.core").qualified_receiver(value) or value
  assert(not unbound[value],'virtual declarations must be exported to a namespace before use')
  local S=require('typeql.dimensions.set')
  if S.is(value) then
    local binding=rawget(S.state(value),'name_reference')
    if binding then return {['$typeql_name']=binding} end
  end
  local symbol=symbols[value]
  if symbol then return symbol..(slot and ':'..slot or '') end
  if type(value)=='function' then return M.callable(value) end
  local E=require('typeql.metric')
  if E.is_metric(value) and not require('typeql.dimensions.core').is(value) then
    local ref=token();remember(value,ref)
    materialized[value]=true
    local state=E.state(value)
    append{kind='metric_view',ref=ref,project=M.reference(state.project),native=state.native_id}
    return ref
  end
  if S.is(value) then
    local owner=require('typeql.dimensions.core').stored_owner(value)
    if slot~='type' and owner and owner.operation and not owner.value then
      M.set_source(value);return symbols[value]
    end
    local syntax=S.syntax(value)
    if syntax and (slot=='type' or not require('typeql.dimensions.core').stored_owner(value)) then return syntax end
    if slot=='type' or not require('typeql.dimensions.core').stored_owner(value) then return S.state(value).key end
  end
  return require('typeql.runtime.definitions').publish(value,nil,true)
end
function M.callable(value,path)
  if symbols[value] then return symbols[value] end
  local ref=token();remember(value,ref)
  local spec=require('typeql.runtime.definitions').callable_record(value,path or '#callable',ref,function(value)return M.reference(value) end)
  append{kind='callable',ref=ref,spec=spec}
  return ref
end
local function type_names(value,components)
  local S=require('typeql.dimensions.set')
  local name=S.name(value);local st=S.state(value)
  local result={name=name,named=st.name~=nil,alias=st.alias_of~=nil,filtered=st.filtered==true,description=st.description,literal_variants=st.literal_variants,definition=st.definition and location(st.definition)}
  if components then
    local children={fields=J.object(),parts=J.array()}
    for _,slot in ipairs{'parent','left','right','primitive','value'} do if S.is(st[slot]) then children[slot=='value' and 'negated' or slot]=type_names(st[slot],true) end end
    for i,part in ipairs(st.parts or {}) do children.parts[i]=type_names(part,true) end
    for _,field in ipairs(st.fields or {}) do children.fields[field.name]=type_names(field.type,true) end
    result.components=children
  end
  return result
end
local function sets(value,options,source_names)
  if symbols[value] then return nil end
  local S=require('typeql.dimensions.set')
  local packet,preferred,pending=S.prepare('declaration',value,nil,options)
  local names=J.object()
  for key,value in pairs(preferred) do names[key]=type_names(value,false) end
  local expressions=J.array()
  for _,value in ipairs(pending) do
    local shape=S.state(value)
    if rawget(shape,'name') and (source_names or rawget(shape,'formula')) then expressions[#expressions+1]={value=M.reference(value,'type'),metadata={name=rawget(shape,'name'),named=true,alias=true,literal_variants=rawget(shape,'literal_variants'),description=rawget(shape,'description'),definition=rawget(shape,'definition') and location(rawget(shape,'definition'))}} end
  end
  return {nodes=packet.nodes,names=names,expression_names=expressions}
end
function M.type_facade(value)
  local S=require('typeql.dimensions.set')
  S.request('restore',value)
  local description=sets(value,nil,true)
  description.names[S.state(value).key]=type_names(value,true)
  local st=S.state(value)
  local origin=require('typeql.runtime.definitions').known_id(st.alias_of or st.canonical_of or value)
  return N.request{operation='module_graph',method='type_facade',key=st.key,names=description.names,origin=origin and N.same_store(origin) and origin or nil}
end
builtins=function(export_names)
  local S=require('typeql.dimensions.set')
  local T=require('typeql.types');local entries,roots,keys={},{},J.array()
  for name,value in pairs(S) do if S.is(value) then entries[#entries+1]={name=name,value=value} end end
  for name,value in pairs{Record=T.record,Pair=T.pair} do entries[#entries+1]={name=name,value=value} end
  table.sort(entries,function(a,b)local x,y=S.state(a.value).key,S.state(b.value).key;return x==y and a.name<b.name or x<y end)
  for i,entry in ipairs(entries) do
    local state=S.state(entry.value);roots[i]=entry.value
    keys[i]={key=state.key,name=export_names and entry.name or state.name or '',definition=state.definition and location(state.definition),description=state.description}
  end
  return {sets=S.prepare('declaration',nil,nil,{types=roots}).nodes,builtins=keys}
end
function M.project(value,spec,model)
  local ref=model and '@typeql:model-project' or token();remember(value,ref)
  local record=builtins();record.kind='project';record.ref=ref;record.model=model;record.name=spec.name;record.dialect=spec.dialect
  append(record)
  return ref..':native'
end
function M.restore(value,id,spec,project,deferred)
  if symbols[value] then if deferred then materialized[value]=nil end;return end
  local ref=token();remember(value,ref);materialized[value]=not deferred and id or nil
  if deferred and spec.kind=='Metric' then raw_results[value]=true end
  append{kind='restore',ref=ref,id=id,spec=spec,project=project and assert(symbols[project])}
end
function M.namespace(value,project,name,where)
  local ref=token();remember(value,ref)
  append{kind='namespace',ref=ref,project=assert(symbols[project]),name=name,location=location(where)}
  return ref..':native'
end
function M.namespace_metadata(namespace,imports,presentation)
  local ns=require('typeql.namespaces').state(namespace)
  append{kind='namespace_metadata',project=assert(symbols[ns.project]),namespace=assert(symbols[namespace]),imports=imports,presentation=presentation}
end
function M.export(namespace,name,value,where)
  local ns=require('typeql.namespaces').state(namespace)
  local valid_name=type(name)=='string' and name:match('^[%a_][%w_]*$')~=nil
  if value==nil then value=M.literal(value,ns.project) end
  local valid=require('typeql.dimensions.core').sets.is(value) or type(value)=='function'
  -- Unsupported Lua keys are shape facts, never serialized tables/functions.
  -- Rust validates the write and publishes its diagnostic through this ref.
  if valid_name and valid then M.bind_virtual(value,ns.name,name,where) end
  local D=require('typeql.dimensions.core')
  local state=valid_name and valid and (D.stored_owner(value) or D.is_expr(value) and D.state(value))
  local doc=state and rawget(state,'doc') or D.sets.is(value) and rawget(D.sets.state(value),'description') or nil
  local source=state and rawget(state,'name_reference') or D.sets.is(value) and rawget(D.sets.state(value),'name_reference') or nil
  append{kind='export',source=source,doc=doc,ref=token(),project=assert(symbols[ns.project]),namespace=assert(symbols[namespace]),
    name=type(name)=='string' and name or nil,invalid_name=not valid_name,invalid=not valid,
    value=valid_name and valid and (type(value)=='function' and M.callable(value,'namespaces.'..ns.name..'.'..name) or M.reference(value)) or nil,location=location(where)}
  return valid_name and valid
end

local function metric_reference(value,project)
  if symbols[value] then return symbols[value] end
  local E=require('typeql.metric')
  if E.is_metric(value) then
    local ref=token()
    append{kind='metric_view',ref=ref,project=assert(symbols[project]),native=E.state(value).native_id}
    return ref
  end
  assert(require('typeql.util').is_plain(value),'expected source metric references')
  local members=J.object()
  for name,child in pairs(value) do members['s:'..name]=metric_reference(child,project) end
  local ref=token()
  append{kind='reference_group',ref=ref,project=assert(symbols[project]),members=members}
  return ref
end
function M.project_member(project,kind,name,value)
  if not symbols[project] then return end
  append{kind='project_member',project=symbols[project],slot=kind,name=name,value=metric_reference(value,project)}
end
function M.virtual_dimension(representation,options)
  local D=require('typeql.dimensions.core');local project=require('typeql.project').implicit()
  representation=representation or D.sets.String;assert(D.sets.is(representation),'dimension representation must be a dimension')
  local ref=token();local where=D.scope.location();local value=D.sets.symbol('',ref,where)
  remember(value,ref);D.symbol_dimension(value,{project=project,type=value,representation=representation,catalog={value}})
  unbound[value]=function(namespace,name,location)
    local spec={};for key,child in pairs(options or {}) do spec[key]=child end
    spec.value=value;spec.namespace=namespace;spec.definition=location
    return M.dimension(project,name,representation,spec)
  end
  return value
end
function M.bind_virtual(value,namespace,name,where)
  local bind=unbound[value];if not bind then return end
  unbound[value]=nil;bind(namespace,name,where)
end
function M.namespace_include(namespace,view,where)
  local ns=require('typeql.namespaces').state(namespace)
  append{kind='namespace_include',project=assert(symbols[ns.project]),namespace=ns.name,view=view,location=location(where)}
end
function M.dimension(project,name,representation,options)
  local D=require('typeql.dimensions.core')
  local S=D.sets
  assert(type(name)=='string' and name:match('^[%a_][%w_]*$'),'invalid dimension name')
  representation=representation or S.String
  assert(S.is(representation),'dimension representation must be a dimension')
  local value=options and options.value
  local ref=value and assert(symbols[value]) or token()
  local loc=options and options.definition or D.scope.location()
  value=value or S.symbol(name,ref,loc)
  S.state(value).name=name;S.state(value).definition=loc
  S.state(value).description=options and options.doc
  remember(value,ref)
  D.symbol_dimension(value,{project=project,type=value,representation=representation,catalog={value},row_fields=options and options.row_fields})
  local record_type=require('typeql.types').record
  local inputs={record_type};if options and options.view then inputs[#inputs+1]=options.view end;if options and options.parent and not symbols[options.parent] then inputs[#inputs+1]=options.parent end;if not symbols[representation] then inputs[#inputs+1]=representation end
  append{kind='dimension',ref=ref,project=assert(symbols[project]),namespace=options and options.namespace,name=name,view=options and options.view and M.reference(options.view,'type'),
    parent=options and options.parent and M.reference(options.parent,'type'),representation=M.reference(representation,'type'),representation_project=D.stored_owner(representation) and M.reference(D.stored_owner(representation).project),sets=sets(nil,{types=inputs}),
    record_type=S.state(record_type).key,null=S.state(S.Null).key,
    location=location(loc),identity_name=options and options.identity_name,simple=not options or options.simple~=false,
    has_identity=not options or options.has_identity~=false,row_fields=options and options.row_fields,doc=options and options.doc}
  D.scope.register(value,{kind='dimension',dimension=value,name=name,definition=loc})
  return value
end
function M.adopt(project,value,name)
  local S=require('typeql.dimensions.set')
  assert(S.is(value),'expected dimension expression')
  return M.dimension(project,name or S.name(value),S.String,{view=value})
end
function M.schema(project,spec)
  assert(not spec.parent or spec.identity,'a dimension parent requires an identity and cannot be combined with one_of')
  assert(spec.relations==nil and spec.fields==nil,'dimension declarations use metrics')
  local value=M.dimension(project,spec.name,spec.identity,{simple=false,identity_name='id',has_identity=spec.identity~=nil,row_fields=true,doc=spec.doc,parent=spec.parent})
  if spec.identity then
    local identity=M.metric(project,value,'id',spec.identity,{identity=true,unique=true},true)
    require('typeql.dimensions.core').state(value).catalog[2]=identity
  end
  require('typeql.dimensions.core').state(value).contracts=spec.metrics
  M.metrics(project,value,spec.metrics or {})
  if spec.variants then
    local alternatives=J.array()
    for i,variant in ipairs(spec.variants) do
      local fields=J.object()
      for name,value in pairs(variant) do
        fields[name]=require('typeql.dimensions.set').is(value) and {type=M.reference(value,'type'),sets=sets(value)} or {literal=N.scalar(value)}
      end
      alternatives[i]=fields
    end
    append{kind='variants',project=assert(symbols[project]),domain=assert(symbols[value]),alternatives=alternatives,null=require('typeql.dimensions.set').state(require('typeql.dimensions.set').Null).key,location=location()}
  end
  assert(spec.import==nil,'dimension import lists have been removed; use tq.use')
  return value
end
local function changed_dimension(domain)
  if not materialized[domain] then return end
  local D=require('typeql.dimensions.core')
  local owner=D.stored_owner(domain)
  local previous=rawget(owner,'value')
  local definitions=require('typeql.runtime.definitions')
  if previous then
    local plan=require('typeql.metric').state(previous).plan
    if plan then require('typeql.ast').forget_plan(plan.id) end
    definitions.forget(previous)
  end
  definitions.forget(domain);materialized[domain]=nil
  rawset(owner,'value',nil);D.symbol_dimension(domain,owner)
end
local function publication_namespace(namespace)
  if not namespace then return nil end
  local state=assert(require('typeql.namespaces').state(namespace),'expected a namespace')
  assert(state.name,'cannot publish through a namespace view')
  return state.name
end
function M.declare(domain,name,returns,options,namespace,path)
  local spec={};for key,value in pairs(options or {}) do spec[key]=value end
  spec.namespace=publication_namespace(namespace);spec.access_path=path
  return M.metric(require('typeql.project').implicit(),domain,name,returns,spec)
end
function M.publish_metric(domain,name,value,namespace,path,cube_measure)
  local D=require('typeql.dimensions.core');assert(D.sets.is(domain),'metric receiver must be a dimension')
  local p=require('typeql.project').implicit()
  local expression=D.is(value) and value or M.literal(value,p)
  local ref=token()
  append{kind='formula',declaration=true,ref=ref,project=M.reference(p),namespace=publication_namespace(namespace),cube_measure=cube_measure,
    access_path=path,domain=M.reference(domain),name=name,formula={reference=M.reference(expression)},location=location()}
end
function M.metric(project,domain,name,returns,options,schema_field)
  local D=require('typeql.dimensions.core')
  assert(D.sets.is(domain),'metric domain must be a dimension')
  assert(type(name)=='string' and name:match('^[%a_][%w_]*$'),'invalid metric name')
  assert(D.sets.is(returns),'source metric requires a declared result dimension')
  options=options or {}
  if schema_field then changed_dimension(domain) end
  local value=options.value
  local ref=value and assert(symbols[value]) or token();local loc=options.definition or D.scope.location()
  value=value or D.symbol_declaration{declaration=true,domain=domain,type=not options.nullable and returns or nil,
    declared_type=returns,nullable=options.nullable==true,implementation=options.implementation,
    source=domain,project=project,name=name,definition=loc,doc=options.doc,inverse=options.inverse==true}
  local state=D.state(value);state.name=name;state.definition=loc;state.doc=options.doc
  if schema_field then
    local owner=D.state(domain);owner.declared_fields=owner.declared_fields or {};owner.declared_fields[name]=true
  end
  remember(value,ref)
  append{kind='field',ref=ref,project=assert(symbols[project]),namespace=options.namespace,access_path=options.access_path,domain=M.reference(domain),name=name,
    returns=M.reference(returns,'type'),returns_project=D.stored_owner(returns) and M.reference(D.stored_owner(returns).project),sets=sets(returns),null=D.sets.state(D.sets.Null).key,
    location=location(loc),doc=options.doc,unique=options.inverse==true or options.unique==true,
    nullable=options.nullable==true,unused=options.unused==true,identity=schema_field and options.identity==true,
    inverse_alias=schema_field and name=='id' and options.inverse==true,schema_field=schema_field==true}
  return value
end
function M.metrics(project,domain,spec)
  local C=require('typeql.contract')
  local D=require('typeql.dimensions.core')
  local names={};for name in pairs(spec) do names[#names+1]=name end;table.sort(names)
  local catalog=D.state(domain).catalog or {domain}
  for _,name in ipairs(names) do
    local contract=C.declared(spec[name])
    local options={};for key,value in pairs(contract) do if key~='definition' then options[key]=value end end
    catalog[#catalog+1]=M.metric(project,domain,name,contract.returns,options,true)
  end
  D.catalog(domain,catalog)
  return domain
end
local function file_scope_context(project,context)
  -- Caller-supplied display/capture metadata never selects a DSL file scope.
  local actual=require('typeql.dimensions.scope').capture()
  return {path=actual.path},project or require('typeql.project').implicit()
end
function M.default_namespace(path,namespace)
  append{kind="default_namespace",path=path,namespace=namespace,location=location()}
end
function M.file_scope(path,imports,reset_default)
  local project=require('typeql.project').implicit()
  append{kind='file_scope',project=assert(symbols[project]),path=path,scope={imports=imports},reset_default=reset_default}
end
local function catalogue_request(value,context,fields)
  local D=require('typeql.dimensions.core')
  fields.operation='module_graph';fields.receiver=M.reference(value)
  M.materialize(value)
  fields.scope=file_scope_context(D.state(value).project,context)
  return N.request(fields)
end
function M.resolve_member(value,name,context)
  local result=catalogue_request(value,context,{method='resolve_member',name=name})
  if result==J.null then return nil end
  local candidate=result.candidate
  candidate.value=M.record(candidate.reference) or require('typeql.runtime.definitions').get_reference(candidate.facade)
  candidate.entry=require('typeql.dimensions.scope').entry(candidate.value)
  return candidate,result.full
end
function M.interface(value,context,options)
  local D=require('typeql.dimensions.core');local E=require('typeql.metric');options=options or {}
  local result,unowned
  if D.sets.is(value) and not D.stored_owner(value) then
    local scope,project=file_scope_context(nil,context)
    if not project then local result=E.builtin_interface(nil,{type=value,dimension_kind='dimension'});result.metrics={};return result end
    unowned=true
    result=N.request{operation='module_graph',method='interface',receiver_type=M.reference(value,'type'),project=M.reference(project),scope=scope,semantic=true,all_namespaces=options.all_namespaces}
  else
    result=catalogue_request(value,context,{method='interface',semantic=options.semantic,all_namespaces=options.all_namespaces})
  end
  local definitions=require('typeql.runtime.definitions')
  for _,entry in ipairs(result.metrics) do
    for key,child in pairs(entry) do if child==J.null then entry[key]=nil end end
    if entry.declaration then
      local declaration=M.record(entry.declaration_reference) or definitions.get_reference(entry.declaration)
      entry.definition=D.state(declaration).definition
      entry.declaration=nil;entry.declaration_reference=nil
    end
    if entry.metric then
      entry.metric=definitions.get_reference(entry.metric)
      if entry.lowering_error then
        local state={};for key,child in pairs(D.state(entry.metric)) do state[key]=child end
        state.lowering_error=entry.lowering_error;entry.metric=D.restore_expression(state)
      end
    end
    if entry.domain then entry.domain=definitions.get_reference(entry.domain) end
  end
  return E.interface_functions(result,not unowned and value or nil)
end
local function node(kind,project,fields)
  local ref=token()
  fields.kind=kind;fields.ref=ref;fields.project=M.reference(project);fields.location=location()
  if not project then
    fields.builtin_context=true;builtin_context=true
  end
  local value
  if fields.dimension_result then
    local D=require('typeql.dimensions.core')
    value=D.sets.symbol(fields.label or 'Result',ref,fields.location)
    D.symbol_dimension(value,{project=project,type=value,row_fields=fields.row_fields~=false,catalog={value},declared_fields=fields.declared_fields,imported_fields=fields.imported_fields})
  else value=fields.raw_result and require('typeql.metric').raw_reference(project) or require('typeql.dimensions.core').symbol_expression(project,ref) end
  if fields.raw_result then raw_results[value]=true end
  remember(value,ref);append(fields)
  return value
end
local function argument(value)
  local D=require('typeql.dimensions.core')
  value=D.qualified_receiver(value) or value
  if D.sets.is(value) then return {reference=D.stored_owner(value) and M.reference(value),dimension=M.reference(value,'type'),sets=sets(value)} end
  if D.is(value) or require('typeql.metric').is_metric(value) then
    local state=D.is(value) and D.state(value)
    if state and rawget(state,'literal_syntax') then return state.literal_syntax end
    return {reference=M.reference(value),member_of=state and state.member_of and M.reference(state.member_of,'type'),
      member=state and state.member and M.reference(state.member)}
  end
  if D.is_value(value) then local state=D.fact_state(value);return {kind=type(state.value),value=N.scalar(state.value),dtype=M.reference(state.type,'type')} end
  if value==nil then return {kind='nil',value=J.null} end
  if require('typeql.contract').is_field(value) then
    return {kind='declaration',dtype=M.reference(value.returns,'type'),unused=value.unused,unique=value.unique,doc=value.doc,sets=sets(value.returns)}
  end
  if require('typeql.fields').is_fields(value) then
    local entries=J.array()
    for i,entry in ipairs(value:entries()) do entries[i]={name=entry.name,value=argument(entry.value),doc=entry.description} end
    return {kind='fields',entries=entries}
  end
  if require('typeql.util').is_plain(value) then
    local entries=J.object()
    for name,child in pairs(value) do entries[type(name):sub(1,1)..':'..tostring(name)]=argument(child) end
    return {kind='table',entries=entries}
  end
  assert(type(value)=='string' or type(value)=='number' or type(value)=='boolean','expected scalar expression')
  return {kind=type(value),value=N.scalar(value)}
end
function M.build_cube(by,metrics,namespace,path)
  local function named(value,kind)
    assert(require('typeql.util').is_plain(value),'cube '..kind..' require a named table')
    local names={}
    for name in pairs(value) do
      assert(type(name)=='string' and name:match('^[%a_][%w_]*$'),'invalid cube '..kind..' name')
      assert(name~='level','cube reserves the level metric')
      names[#names+1]=name
    end
    table.sort(names)
    return names
  end
  local roles=named(by,'roles')
  local measures=named(metrics,'metrics')
  assert(#roles>0,'cube requires named roles')
  for _,name in ipairs(measures) do
    assert(by[name]==nil,'cube metric conflicts with role '..name)
  end
  local D=require('typeql.dimensions.core')
  local project=D.state(by[roles[1]]).project
  local rows=node('sdk',project,{name='cube_population',by=argument(by),label='CubeRow',dimension_result=true,row_fields=false})
  local reference=M.reference(rows)
  for _,role in ipairs(roles) do
    local projection=node('sdk',project,{name='cube_axis',value=reference,role=role})
    M.publish_metric(rows,role,projection,namespace,path)
  end
  local level=node('sdk',project,{name='cube_level',value=reference})
  M.publish_metric(rows,'level',level,namespace,path)
  for _,name in ipairs(measures) do
    M.publish_metric(rows,name,metrics[name],namespace,path,true)
  end
  return rows
end
function M.literal(value,project)
  return node('sdk',project,{name='literal',value=argument(value)})
end
function M.duration(name,value)
  local syntax={kind='number',value=N.scalar(value),duration_unit=name}
  local result=node('sdk',nil,{name='duration',value=syntax})
  return result
end
local function qualified_scope(value,project,path)
  local D=require('typeql.dimensions.core')
  local context=path and {path=path} or file_scope_context(project)
  local namespace=D.qualified_namespace(value)
  if namespace then
    local state=require('typeql.namespaces').state(namespace)
    context.namespace=state.namespace or state.name;context.views=state.views
    context.source=state.source and M.reference(state.source)
  end
  return context
end
function M.compile(dimension)
  local D=require('typeql.dimensions.core')
  local owner=D.stored_owner(dimension) or (D.is_expr(dimension) and D.state(dimension))
  local project=owner and owner.project or require('typeql.project').implicit()
  return N.request{operation='compile',method='dimension',value=M.reference(dimension),scope=qualified_scope(dimension,project)}
end
function M.materialized_as(dimension,storage,path)
  local D=require('typeql.dimensions.core')
  assert(D.sets.is(dimension),'materialized_as expects a dimension')
  assert(type(storage)=='table' and type(storage.database)=='string' and storage.database~='' and type(storage.table)=='string' and storage.table~='','materialized_as expects database and table')
  for name in pairs(storage) do assert(name=='database' or name=='table','materialized_as accepts only database and table') end
  local project=D.state(dimension).project or require('typeql.project').implicit()
  local source=require('typeql.source').new(project)
  local ref=token();remember(source,ref)
  append{kind='sdk',name='binding_source',ref=ref,project=M.reference(project),domain=M.reference(dimension),storage=storage,scope=qualified_scope(dimension,project,path),location=location()}
  return source
end
function M.catalog(options,path)
  local D=require('typeql.dimensions.core')
  assert(type(options)=='table' and D.sets.is(options.schema),'catalog requires a dimension schema')
  assert(type(options.rows)=='table','catalog requires an explicit rows list')
  assert(options.name==nil or type(options.name)=='string' and options.name~='','catalog name must be a nonempty string')
  for name in pairs(options) do assert(name=='schema' or name=='rows' or name=='name','unknown catalog option '..tostring(name)) end
  local rows=J.array();local count=0
  for index in pairs(options.rows) do assert(type(index)=='number' and index>=1 and index%1==0,'catalog rows must be a dense list');count=count+1 end
  assert(count==#options.rows,'catalog rows must be a dense list')
  for i,row in ipairs(options.rows) do
    assert(require('typeql.util').is_plain(row),'catalog rows must contain column records')
    local copy=J.object()
    for name,value in pairs(row) do
      assert(type(name)=='string' and name~='','catalog columns require nonempty string names')
      local kind=type(value)
      assert(value==J.null or kind=='string' or kind=='boolean' or kind=='number','catalog values must be scalar literals')
      assert(kind~='number' or value==value and value~=math.huge and value~=-math.huge,'catalog literals must be finite')
      copy[name]=value
    end
    rows[i]=copy
  end
  local schema=options.schema;local project=D.state(schema).project or require('typeql.project').implicit()
  local source=require('typeql.source').new(project);local ref=token();remember(source,ref)
  append{kind='sdk',name='binding_catalog',ref=ref,project=M.reference(project),domain=M.reference(schema),rows=rows,label=options.name,scope=qualified_scope(schema,project,path),location=location()}
  return source
end
function M.reverse(target,physical,builder,options)
  local D=require('typeql.dimensions.core');local Source=require('typeql.source')
  assert(D.sets.is(target),'from target must be a dimension')
  assert(type(builder)=='function','from requires an explicit builder function')
  assert(type(options)=='table' and type(options.identity)=='string' and options.identity~='','from requires an explicit inverse identity metric')
  for name in pairs(options) do assert(name=='identity','unknown from option '..tostring(name)) end
  local project=D.state(target).project or require('typeql.project').implicit()
  local named=require('typeql.util').is_plain(physical)
  local names,sources,input={},J.array(),{}
  if named then
    for name,source in pairs(physical) do
      assert(type(name)=='string' and name~='','from sources require nonempty string names')
      assert(Source.state(source),'from source '..name..' must be an explicitly selected source handle or finite catalog')
      names[#names+1]=name
    end
    assert(#names>0,'from expects at least one explicitly selected source');table.sort(names)
  else
    assert(Source.state(physical),'from expects an explicitly selected source handle or finite catalog');names[1]=false
  end
  for i,name in ipairs(names) do
    local source=named and physical[name] or physical
    local reference=M.reference(source)
    sources[i]={name=name or 'source',value=reference}
    input[name or 1]=node('sdk',project,{name='binding_read',source=reference,dimension_result=true,row_fields=false,scope=file_scope_context(project)})
  end
  local decoded=builder(named and input or input[1])
  assert(D.sets.is(decoded) and D.qualified_namespace(decoded),'from builder must return a dimension qualified with its decoded namespace/view')
  append{kind='sdk',name='binding_from',ref=token(),project=M.reference(project),target=M.reference(target),target_scope=qualified_scope(target,project),sources=sources,decoded=M.reference(decoded),decoded_scope=qualified_scope(decoded,project),identity=options.identity,location=location()}
  return target
end
function M.enumeration(project,spec)
  local function data(value)
    if type(value)=='table' then local out={};for key,child in pairs(value) do out[key]=data(child) end;return out end
    return N.scalar(value)
  end
  local entries,names=J.array(),{value=true}
  for i,entry in ipairs(spec.one_of) do
    entries[i]=data(entry)
    if type(entry)=='table' then
      if rawget(entry,'id')~=nil then names.id=true;names.value=nil end
      for name in pairs(entry) do if name~='value' and name~='id' then names[name]=true end end
    end
  end
  return node('sdk',project,{name='enumeration',label=spec.name,description=spec.doc,entries=entries,
    dimension_result=true,row_fields=false,declared_fields=names,scope=file_scope_context(project)})
end
function M.dimension_sum(project,spec)
  local C=require('typeql.contract')
  local D=require('typeql.dimensions.core')
  local alternatives,columns=J.array(),J.array()
  for i,value in ipairs(spec.one_of) do
    assert(D.sets.is(value),'dimension sum expects dimensions')
    alternatives[i]=M.reference(value)
  end
  local types={}
  for name,contract in pairs(spec.metrics or {}) do
    local field=C.declared(contract)
    columns[#columns+1]={name=name,returns=M.reference(field.returns,'type'),doc=field.doc}
    types[#types+1]=field.returns
  end
  table.sort(columns,function(a,b)return a.name<b.name end)
  local variants=J.array()
  for i,variant in ipairs(spec.variants or {}) do
    local fields=J.object();for name,value in pairs(variant) do fields[name]=argument(value) end;variants[i]=fields
  end
  return node('sdk',project,{name='dimension_sum',label=spec.name,description=spec.doc,alternatives=alternatives,
    columns=columns,variants=spec.variants and variants,sets=sets(nil,{types=types}),dimension_result=true,scope=file_scope_context(project)})
end
function M.product(name,...)
  local D=require('typeql.dimensions.core')
  local E=require('typeql.metric')
  local args=table.pack(...)
  local named=name=='tuple' and args.n==1 and not D.is(args[1])
  local entries=named and D.sets.product_entries(args[1]) or {}
  if not named then
    assert(args.n>=2,'tq.pair expects at least two dimensions')
    for i=1,args.n do entries[i]={value=args[i]} end
  end
  local values,project=J.array(),nil
  for i,entry in ipairs(entries) do
    local state=D.stored_owner(entry.value) or D.is_expr(entry.value) and D.state(entry.value) or E.is_metric(entry.value) and E.state(entry.value)
    if state then project=project or rawget(state,'project') end
    values[i]={name=entry.name,value=argument(entry.value)}
  end
  return node('sdk',project,{name=name,values=values,named=named,scope=file_scope_context(project)})
end
function M.support(name,value,dimension)
  local D=require('typeql.dimensions.core')
  local project=D.state(value).project
  local target=dimension and {dimension=M.reference(dimension,'type'),reference=symbols[dimension],sets=sets(dimension)}
  local result=node('sdk',project,{name=name,value=M.reference(value),target=target,dimension_result=name=='defined',scope=file_scope_context(project)})
  if dimension then local state=D.state(result);state.member_of=dimension;state.member=value end
  return result
end
function M.union(values,options)
  assert(type(values)=='table' and #values>=2,'tq.one_of expects an array of at least two metrics')
  local D=require('typeql.dimensions.core')
  local references=J.array()
  for i,value in ipairs(values) do
    assert(D.is(value),'one_of expects dimensions or metrics as Defined(f)')
    references[i]=M.reference(value)
  end
  options=options or {}
  local first=values[1]
  return node('sdk',D.state(first).project,{name='one_of',alternatives=references,
    label=options.name or 'Union',description=options.doc,dimension_result=true,scope=file_scope_context()})
end
function M.member(receiver,name,access,namespace)
  assert(type(name)=='string','metric application uses receiver.name; receiver[metric] has been removed')
  local D=require('typeql.dimensions.core')
  local owner=D.stored_owner(receiver)
  if access=='fields' then
    if owner and (owner.masked_fields and owner.masked_fields[name] or owner.imported_fields and not owner.imported_fields[name]) then return nil end
    if not (owner and owner.declared_fields and owner.declared_fields[name]) then
      M.materialize(receiver)
      if not require('typeql.metric').field(D.unwrap(receiver),name) then return nil end
    end
  end
  if owner and owner.operation and not owner.value then M.set_source(receiver) end
  local project=D.sets.is(receiver) and (owner and owner.project or require('typeql.project').implicit())
    or (D.is(receiver) and D.state(receiver) or require('typeql.metric').state(receiver)).project
  local context=file_scope_context(project)
  if namespace then context.namespace=namespace.namespace or namespace.name;context.views=namespace.views;context.source=namespace.source and M.reference(namespace.source) end
  local raw=not D.is(receiver) and require('typeql.metric').is_metric(receiver)
  local value=node('member',project,{receiver=M.reference(receiver),name=name,scope=context,access=access,raw_result=raw})
  if not raw and not access and (name=='fields' or name=='ops') then
    local state=D.state(value);state.member_namespace=name;state.namespace_receiver=receiver
  end
  return value
end
function M.set_source(value,query)
  if symbols[value] then
    if query then M.materialize(value);return require("typeql.dimensions.core").stored_owner(value).value end
    return value
  end
  local D=require('typeql.dimensions.core')
  local owner=assert(D.stored_owner(value))
  local dtype=M.reference(value,'type')
  local function operand(value)
    if not value then return nil end
    if D.stored_owner(value) and D.stored_owner(value).operation and not D.stored_owner(value).value then M.set_source(value) end
    return {reference=D.stored_owner(value) and M.reference(value),dimension=M.reference(value,'type')}
  end
  local left,right=operand(owner.left),operand(owner.right)
  local description=sets(value,nil,true)
  local scalar_type=owner.scalar_type and (rawequal(owner.scalar_type,value) and dtype or M.reference(owner.scalar_type,'type'))
  local ref=token();if not query then remember(value,ref) end
  append{kind='set_source',ref=ref,project=M.reference(owner.project),dtype=dtype,name=rawget(D.sets.state(value),'name'),operation=owner.operation,
    left=left,right=right,identity=owner.literal_identity,scalar_type=scalar_type,element_type=owner.element_type and M.reference(owner.element_type,'type'),sets=description,location=location()}
  if query then
    M.materialize(owner.project)
    return require("typeql.metric").from_engine(N.request{operation="module_graph",method="resolve",value=ref..":row"})
  end
  return value
end
function M.binary(left,right,operator)
  local D=require('typeql.dimensions.core')
  local E=require('typeql.metric')
  local peer=(D.is(left) or E.is_metric(left)) and left or right
  local function project(value) return (D.is(value) and D.state(value) or E.is_metric(value) and E.state(value) or {}).project end
  return node('binary',project(left) or project(right),{left=argument(left),right=argument(right),operator=operator,raw_result=not D.is(peer)})
end
function M.unary(value,operator)
  local D=require('typeql.dimensions.core')
  return node('unary',(D.is(value) and D.state(value) or require('typeql.metric').state(value)).project,{value=M.reference(value),operator=operator,raw_result=not D.is(value)})
end
function M.call(value,...)
  local args=table.pack(...);local arguments=J.array()
  for i=1,args.n do arguments[i]=argument(args[i]) end
  local D=require('typeql.dimensions.core')
  local project=(D.is(value) and D.state(value) or require('typeql.metric').state(value)).project
  return node('call',project,{callee=M.reference(value),arguments=arguments,scope=file_scope_context(project),raw_result=not D.is(value) or D.state(value).raw_call})
end
function M.builtin(value,name,values,options)
  local D=require('typeql.dimensions.core')
  local state=D.is(value) and D.state(value) or require('typeql.metric').state(value)
  local arguments=J.array();for i=1,values.n or #values do arguments[i]=argument(values[i]) end
  local parameters=J.object();for key,value in pairs(options or {}) do parameters[key]=key=='returns' and M.reference(value,'type') or value end
  local dimension_result=name=='filter' and D.sets.is(value)
  return node('call',state.project,{callee=M.reference(value),builtin=name,arguments=arguments,options=parameters,raw_result=not dimension_result,dimension_result=dimension_result,row_fields=false})
end
local function load_projection(value,symbol)
  M.flush()
  local id=N.request{operation='module_graph',method='resolve',value=symbol}
  local P=require('typeql.project')
  if type(value)=='function' then
    require('typeql.namespaces').restore_function(value,id)
  elseif P.is_project(value) then
    local native=N.request{operation='module_graph',method='resolve',value=symbol..':native'}
    P.resolve(value,native)
  elseif raw_results[value] then
    local spec=N.request{operation='storage',method='definition_get',id=id}
    local E=require('typeql.metric')
    if spec.kind=='Error' then E.symbol(value,E.state(value).project,nil,spec.message)
    else E.adopt(value,spec.native_id or spec.syntax.value) end
  else
    local D=require('typeql.dimensions.core')
    local state=D.stored_owner(value) or D.state(value)
    M.materialize(state.project)
    require('typeql.runtime.definitions').get(id,nil,value)
  end
  require('typeql.runtime.definitions').remember(value,id)
  materialized[value]=id
end
function M.materialize(value)
  local S=require('typeql.dimensions.set')
  if S.is(value) and rawget(S.state(value),'name_reference') then
    N.request{operation='module_graph',method='resolve',value=M.reference(value,'type'),_construction_barrier=true}
    local binding=rawget(S.state(value),'name_reference')
    local id=N.request{operation='module_graph',method='namespace_member',namespace=binding.namespace,name=binding.name}
    require('typeql.runtime.definitions').get(id,nil,value)
    return
  end
  if materialized[value] or not symbols[value] then return end
  assert(not materializing[value],'recursive projection read')
  materializing[value]=true
  local ok,failure=xpcall(function() return load_projection(value,symbols[value]) end,function(failure)
    return failure
  end)
  materializing[value]=nil
  if not ok then error(failure,0) end
end
function M.project_data(value)
  M.materialize(value)
  local id=materialized[value] or require('typeql.runtime.definitions').known_id(value)
  assert(type(id)=='number','project has no persisted facade')
  return N.request{operation='storage',method='definition_get',id=id}
end
return M
