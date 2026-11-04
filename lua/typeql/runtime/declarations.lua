-- Syntax records only. Native projections are read by the remaining expression
-- adapters; declaration construction itself never waits for the engine.
local N=require('typeql.native')
local J=require('typeql.json')
local M={}
local records=J.array()
local sequence=0
function M.cursor() return sequence end
local symbols=setmetatable({}, {__mode='k'})
local objects=setmetatable({}, {__mode='v'})
local function remember(value,ref) symbols[value]=ref;objects[ref]=value end
local materializing=setmetatable({}, {__mode='k'})
local materialized=setmetatable({}, {__mode='k'})
local generation=N.reference_generation()
function M.begin_request() local current=N.reference_generation();if current~=generation then generation=current;symbols=setmetatable({}, {__mode='k'});materialized=setmetatable({}, {__mode='k'}) end end
local function token() return '@typeql:'..N.resource() end
local function location(value)
  value=value or require('typeql.dimensions.scope').location()
  return {path=value.path,line=value.line,first=value.first,last=value.last,main=value.main}
end
local function append(record)
  sequence=sequence+1;record.sequence=sequence
  records[#records+1]=record
  if #records>=64 then M.flush() end
end
function M.flush()
  if #records==0 then return end
  local batch=records;records=J.array()
  N.emit{operation='module_graph',method='append',records=batch}
end
function M.symbol(value) return symbols[value] end
function M.record(ref) return objects[ref] end
function M.reference(value,slot)
  local symbol=symbols[value]
  if symbol then return symbol..(slot and ':'..slot or '') end
  if type(value)=='function' then return M.callable(value) end
  local S=require('typeql.dimensions.set')
  if S.is(value) then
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
local function sets(value,options)
  if symbols[value] then return nil end
  local S=require('typeql.dimensions.set')
  local packet,preferred=S.prepare('declaration',value,nil,options)
  local names=J.object()
  for key,value in pairs(preferred) do local st=S.state(value);names[key]={name=S.name(value),named=st.name~=nil,alias=st.alias_of~=nil,literal_variants=st.literal_variants,definition=st.definition and location(st.definition)} end
  return {nodes=packet.nodes,names=names}
end
function M.project(value,spec,model)
  local ref=token();remember(value,ref)
  local S=require('typeql.dimensions.set')
  local roots,keys={},J.array()
  for _,value in pairs(S) do if S.is(value) then roots[#roots+1]=value end end
  local T=require('typeql.types');roots[#roots+1]=T.record;roots[#roots+1]=T.pair
  table.sort(roots,function(a,b)return S.state(a).key<S.state(b).key end)
  for i,value in ipairs(roots) do
    local state=S.state(value)
    keys[i]={key=state.key,name=state.name or '',definition=state.definition and location(state.definition),description=state.description}
  end
  append{kind='project',ref=ref,model=model,name=spec.name,dialect=spec.dialect,sets=S.prepare('declaration',nil,nil,{types=roots}).nodes,builtins=keys}
  return ref..':native'
end
function M.restore(value,id,spec,project)
  if symbols[value] then return end
  local ref=token();remember(value,ref);materialized[value]=id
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
  append{kind='export',project=assert(symbols[ns.project]),namespace=assert(symbols[namespace]),
    name=name,value=type(value)=='function' and M.callable(value,'namespaces.'..ns.name..'.'..name) or M.reference(value),location=location(where)}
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
function M.project_reverse(project,plan,binding)
  if not symbols[project] then return end
  append{kind='project_reverse',project=symbols[project],plan=plan.id,binding={mode=binding.mode,
    target=metric_reference(binding.target,project),from=metric_reference(binding.from,project),model=metric_reference(binding.model,project)}}
end
function M.dimension(project,name,representation,options)
  local D=require('typeql.dimensions.core')
  local S=D.sets
  assert(type(name)=='string' and name:match('^[%a_][%w_]*$'),'invalid dimension name')
  representation=representation or S.String
  assert(S.is(representation),'dimension representation must be a dimension')
  local ref=token()
  local loc=D.scope.location()
  local value=S.symbol(name,ref,loc)
  S.state(value).description=options and options.doc
  remember(value,ref)
  D.symbol_dimension(value,{project=project,type=value,representation=representation,catalog={value},row_fields=options and options.row_fields})
  local record_type=require('typeql.types').record
  local inputs={record_type};if options and options.view then inputs[#inputs+1]=options.view end;if options and options.parent and not symbols[options.parent] then inputs[#inputs+1]=options.parent end;if not symbols[representation] then inputs[#inputs+1]=representation end
  append{kind='dimension',ref=ref,project=assert(symbols[project]),name=name,view=options and options.view and M.reference(options.view,'type'),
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
    local identity=M.metric(project,value,'id',spec.identity,{identity=true,unique=true,lowered=false})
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
  return require('typeql.dimensions.schema').import(value,spec.import)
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
function M.metric(project,domain,name,returns,options)
  local D=require('typeql.dimensions.core')
  assert(D.sets.is(domain),'metric domain must be a dimension')
  assert(type(name)=='string' and name:match('^[%a_][%w_]*$'),'invalid metric name')
  assert(D.sets.is(returns),'source metric requires a declared result dimension')
  options=options or {}
  changed_dimension(domain)
  local ref=token();local loc=options.definition or D.scope.location()
  local value=D.symbol_declaration{native_id=ref..':native',declaration=true,domain=domain,type=not options.nullable and returns or nil,
    declared_type=returns,nullable=options.nullable==true,implementation=options.implementation,
    source=domain,project=project,name=name,definition=loc,doc=options.doc,inverse=options.inverse==true}
  remember(value,ref)
  append{kind='field',ref=ref,project=assert(symbols[project]),domain=assert(symbols[domain]),name=name,
    returns=M.reference(returns,'type'),returns_project=D.stored_owner(returns) and M.reference(D.stored_owner(returns).project),sets=sets(returns),null=D.sets.state(D.sets.Null).key,
    location=location(loc),doc=options.doc,unique=options.inverse==true or options.unique==true,
    nullable=options.nullable==true,unused=options.unused==true,identity=options.identity==true,lowered=options.lowered~=false,
    inverse_alias=name=='id' and options.inverse==true}
  return value
end
function M.metrics(project,domain,spec)
  local C=require('typeql.contract')
  local D=require('typeql.dimensions.core')
  local names={};for name in pairs(spec) do names[#names+1]=name end;table.sort(names)
  local catalog=D.state(domain).catalog or {domain}
  for _,name in ipairs(names) do
    local contract=C.declared(spec[name])
    local options={};for key,value in pairs(contract) do if key~='definition' then options[key]=value end end;options.lowered=false
    catalog[#catalog+1]=M.metric(project,domain,name,contract.returns,options)
  end
  D.catalog(domain,catalog)
  return domain
end
function M.materialize(value)
  if materializing[value] or materialized[value] then return end
  local symbol=symbols[value]
  if not symbol then return end
  materializing[value]=true
  M.flush()
  local id=N.request{operation='module_graph',method='resolve',value=symbol}
  local P=require('typeql.project')
  if type(value)=='function' then
    require('typeql.namespaces').restore_function(value,id)
  elseif P.is_project(value) then
    local native=N.request{operation='module_graph',method='resolve',value=symbol..':native'}
    P.resolve(value,native)
  else
    local D=require('typeql.dimensions.core')
    local state=D.stored_owner(value) or D.state(value)
    M.materialize(state.project)
    require('typeql.runtime.definitions').get(id,nil,value)
  end
  require('typeql.runtime.definitions').remember(value,id)
  materialized[value]=id
  materializing[value]=nil
end
return M
