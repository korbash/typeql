-- Persistent SDK definitions, not a serializer for Lua runtime objects.
-- Formula/source/plan data stays in Rust; only facade metadata and IDs live here.
local N=require('typeql.native')
local J=require('typeql.json')
local D=require('typeql.dimensions.core')
local S=D.sets
local E=require('typeql.metric')
local T=require('typeql.types')
local P=require('typeql.project')
local NS=require('typeql.namespaces')
local M={}
local runtime_environment=_G
local runtime_require=require
local instrument_callable
local module_loader
function M.set_environment(environment,loader,instrument,physical_loader)
  runtime_environment=environment;runtime_require=loader;instrument_callable=instrument;module_loader=physical_loader
end
local decode_scope
local scope_maps=setmetatable({}, {__mode='k'})
local scope_aliases=setmetatable({}, {__mode='k'})
local callable_indexes={}
local ids=setmetatable({}, {__mode='k'})
local restored=setmetatable({}, {__mode='v'})
local functions=setmetatable({}, {__mode='k'})
local module_ids=setmetatable({}, {__mode="k"})
local module_bindings=setmetatable({}, {__mode="k"})
local module_callables=setmetatable({}, {__mode="k"})
local module_names=setmetatable({}, {__mode="k"})
function M.remember(value,id) ids[value]=id;restored[id]=value end
function M.remember_module(value,id,name,seen,path)
  if type(value)~='table' and type(value)~='function' then return end
  local binding=path and {kind='Member',value={module=name,name=path}} or {kind='Module',value=name}
  if path==false then binding=false end
  local previous=module_bindings[value]
  if previous~=nil and (previous==false or binding==false or J.encode(previous)~=J.encode(binding)) then binding=false end
  module_ids[value]=id;module_bindings[value]=binding
  if require('typeql.util').is_plain(value) then
    seen=seen or {};if seen[value] then return end;seen[value]=true
    for field,child in pairs(value) do if type(field)=='string' then M.remember_module(child,id,name,seen,path==nil and field or false) end end
  end
end
function M.mark_module(value,name,seen)
  if type(value)=="function" then module_callables[value]=true;module_names[value]=name
  elseif require("typeql.util").is_plain(value) then seen=seen or {};if seen[value] then return end;seen[value]=true;for _,v in pairs(value) do M.mark_module(v,name,seen) end end
  local namespace=NS.state(value)
  if namespace and namespace.values then for _,child in pairs(namespace.values) do M.mark_module(child,name,seen) end end
end
local registry_module
local registry_loader=require
local current_registry
local ready_registries=setmetatable({}, {__mode='k'})
local dirty_values=setmetatable({}, {__mode="k"})
local model_dirty=false
local publishing=false
local observing=false
local registry_inputs
local registry_publication
local last_inputs
local function traceback(err)
  if type(err)=='table' then err.message=debug.traceback(tostring(err),2);return err end
  return debug.traceback(tostring(err),2)
end
function M.begin_request()
  current_registry=nil;registry_module=nil;registry_inputs=nil;registry_publication=nil;last_inputs=nil
  ready_registries=setmetatable({}, {__mode='k'})
  dirty_values=setmetatable({}, {__mode='k'})
  restored=setmetatable({}, {__mode='v'})
  callable_indexes={};model_dirty=false;publishing=false;observing=false
  M.built=nil;M.factory_fallback=nil;M.executed_recipes=nil;M.executed_constructors=nil;M.constructor_memo_hits=nil
  P.begin_request();require('typeql.runtime.declarations').begin_request();E.begin_request();S.begin_request();T.begin_request();D.scope.begin_request();require('typeql.ast').begin_request()
end
-- Weak facade metadata belongs to its live object (including CLI transport
-- handles); command environments and registries must not retain those objects.
function M.end_request()
  current_registry=nil;registry_module=nil;registry_inputs=nil;registry_publication=nil;last_inputs=nil
  runtime_environment=_G;runtime_require=require;registry_loader=require
  instrument_callable=nil;module_loader=nil
  callable_indexes={}
  D.scope.end_request()
  local graph=package.loaded['typeql.relationship_graph'];if graph then graph.end_request() end
end
local function with_inputs_mode(isolated,fn,...)
  if observing then
    N.request{operation='storage',method='input_group_begin',isolated=isolated}
    local result=table.pack(xpcall(fn,traceback,...))
    if result[1] then N.request{operation='storage',method='flush'} end
    last_inputs=N.request{operation='storage',method='input_group_end'}
    if not result[1] then error(result[2],0) end
    return table.unpack(result,2,result.n)
  end
  observing=true
  N.request{operation='storage',method='input_group_begin',isolated=isolated}
  local open,lines,getenv,load,execute,popen,dofile_original,run_process=io.open,io.lines,os.getenv,loadfile,os.execute,io.popen,dofile,N.run_process
  io.open=function(path,mode,...)
    if type(path)=='string' and (mode==nil or mode:sub(1,1)=='r') then N.observe_bytes(require('typeql.paths').absolute(path)) end
    return open(path,mode,...)
  end
  io.lines=function(path,...) if path then N.observe_bytes(require('typeql.paths').absolute(path)) end;N.request{operation='storage',method='observe_effect',event='io.lines',path=path};return lines(path,...) end
  os.getenv=function(name) local value=getenv(name);N.request{operation='storage',method='environment',name=name,hash=N.environment_digest(value)};return value end
  loadfile=function(path,...) if path then N.observe(require('typeql.paths').absolute(path)) end;return load(path,...) end
  dofile=function(path) if path then N.observe(require('typeql.paths').absolute(path)) end;N.request{operation='storage',method='observe_effect',event='dofile',path=path};return dofile_original(path) end
  os.execute=function(...) N.request{operation="storage",method="observe_effect",event="os.execute"};return execute(...) end
  io.popen=function(...) N.request{operation="storage",method="observe_effect",event="io.popen"};return popen(...) end
  N.run_process=function(...) N.request{operation="storage",method="observe_effect",event="native.run_process"};return run_process(...) end
  local result=table.pack(xpcall(fn,traceback,...))
  io.open,io.lines,os.getenv,loadfile,os.execute,io.popen=open,lines,getenv,load,execute,popen
  dofile,N.run_process=dofile_original,run_process
  observing=false
  if result[1] then N.request{operation='storage',method='flush'} end
  last_inputs=N.request{operation='storage',method='input_group_end'}
  if not result[1] then error(result[2],0) end
  return table.unpack(result,2,result.n)
end
local function with_inputs(fn,...) return with_inputs_mode(false,fn,...) end
M.with_inputs=with_inputs
local function location(value)
  return value and {path=value.path,line=value.line,first=type(value.first)=='number' and value.first or nil,last=type(value.last)=='number' and value.last or nil,main=value.main==true}
end
local function clean(value)
  if value~=J.null then return value end
end
local function sorted(values)
  local keys={};for key in pairs(values) do keys[#keys+1]=key end
  table.sort(keys,function(a,b) return tostring(a)<tostring(b) end);return keys
end
local function key(value)
  assert(type(value)=='string' or type(value)=='number','registry keys must be strings or numbers')
  return type(value):sub(1,1)..':'..tostring(value)
end
local function unkey(value)
  return value:sub(1,2)=='n:' and tonumber(value:sub(3)) or value:sub(3)
end
local function group(members,on_get,restore_value)
  local changed,values={},{}
  local array_length=0;while members["n:"..(array_length+1)] do array_length=array_length+1 end
  local function lookup(name)
    if changed[name] then return values[name] end
    local id=members[key(name)]
    local value
    if id then if restore_value then value=restore_value(id) else value=M.get(id) end end
    if value and on_get then on_get(name,value) end
    return value
  end
  return setmetatable({}, {
    __index=function(_,name) return lookup(name) end,
    __pairs=function()
      local names={};for name in pairs(members) do names[unkey(name)]=true end
      for name in pairs(changed) do names[name]=values[name]~=nil or nil end
      local name
      return function()
        while true do
          name=next(names,name);if name==nil then return end
          local value=lookup(name);if value~=nil then return name,value end
        end
      end
    end,
    __len=function() return array_length end,
    __newindex=function(_,name,value) changed[name]=true;values[name]=value;if name==array_length+1 and value~=nil then array_length=array_length+1 end end,
    __metatable='TypeQL registry',
  })
end
local function project_id(value) return value and P.state(value).native_id end
local function reference(value)
  if value==nil then return nil end
  if rawequal(value,D.null) then return J.null end
  if P.is_project(value) then return {kind='project',id=project_id(value)} end
  if S.is(value) then
    local st=D.stored_owner(value)
    return {kind='dimension',key=S.state(value).key,name=S.name(value),project=st and project_id(st.project),value=st and st.value and E.state(st.value).native_id}
  end
  if E.is_metric(value) then local st=E.state(value);return {kind='metric',id=st.native_id} end
  if D.is_value(value) then local st=D.fact_state(value);return {kind='fact',type=S.state(st.type).key,value=N.scalar(st.value)} end
  return N.scalar(value)
end
local function expression_signature(st)
  local result={value=E.state(st.value).native_id,dtype=S.state(st.type).key,project=project_id(st.project),source=reference(st.source),domain=reference(st.domain),definition=location(st.definition)}
  for _,name in ipairs{'native_id','name','internal','doc','declaration','identity','inverse','imported','result_local'} do result[name]=st[name] end
  result.formula=st.formula~=nil and st.formula~=false
  result.decl=st.decl and D.state(st.decl).native_id
  if st.identity_owner then
    result.identity_owner=D.is_expr(st.identity_owner) and expression_signature(D.state(st.identity_owner)) or reference(st.identity_owner)
  end
  result.component=st.component and reference(st.component)
  result.components=J.array();for i,value in ipairs(st.components or {}) do result.components[i]=reference(value) end
  if st.projection then result.projection=J.object();for name,value in pairs(st.projection) do result.projection[name]=reference(value) end end
  return result
end
local function type_shape(st,reference)
  local shape=J.object()
  for _,name in ipairs{'parent','left','right','primitive'} do
    if S.is(st[name]) then shape[name]=reference(st[name]) end
  end
  if st.tag=='not' then shape.negated=reference(st.value) end
  if st.parts then shape.parts=J.array();for i,value in ipairs(st.parts) do shape.parts[i]=reference(value) end end
  if st.fields then
    shape.fields=J.array()
    for i,field in ipairs(st.fields) do shape.fields[i]={name=field.name,dtype=reference(field.type),path=field.path} end
  end
  return shape
end
local function same_type_shape(a,b)
  a,b=S.state(a),S.state(b)
  if a.key~=b.key or a.name~=b.name or a.alias_of or b.alias_of or a.canonical_of or b.canonical_of then return false end
  for _,name in ipairs{'parent','left','right','primitive','value'} do if not rawequal(a[name],b[name]) then return false end end
  for _,name in ipairs{'parts','fields'} do
    local left,right=a[name] or {},b[name] or {}
    if #left~=#right then return false end
    for i,item in ipairs(left) do
      if name=='fields' then
        if item.name~=right[i].name or not rawequal(item.type,right[i].type) then return false end
      elseif not rawequal(item,right[i]) then return false end
    end
  end
  return true
end
local function presentation_keys(value)
  local keys,seen=J.array(),{}
  local function visit(value)
    if not S.is(value) then return end
    local st=S.state(value)
    if seen[st.key] then return end
    seen[st.key]=true;keys[#keys+1]=st.key
    for _,name in ipairs{'parent','left','right','primitive','value'} do visit(st[name]) end
    for _,part in ipairs(st.parts or {}) do visit(part) end
    for _,field in ipairs(st.fields or {}) do visit(field.type) end
  end
  visit(value)
  return keys
end
local function definition_id(value,path,component_id)
  if value==nil then return N.identity('sdk-literal',J.null,false) end
  if rawequal(value,D.null) then return N.identity('sdk-fact',{type=S.state(S.Null).key,value=J.null},false) end
  if S.is(value) then
    local owner=D.stored_owner(value)
    if not owner then return require('typeql.runtime.declarations').type_facade(value) end
    local st=S.state(value)
    local signature={key=st.key,name=S.name(value),named=st.name~=nil,alias=st.alias_of~=nil,definition=location(st.definition),description=st.description,filtered=st.filtered==true,literal_variants=st.literal_variants}
    signature.shape=type_shape(st,component_id)
    -- Reconstructed grouping types can choose another display alias. Their
    -- fields still belong to the same native formula, independently of its label.
    if owner.group_result then return N.identity('sdk-group-dimension',{key=st.key,project=project_id(owner.project),value=E.state(owner.value).native_id},false) end
    local data={project=project_id(owner.project),value=owner.value and E.state(owner.value).native_id,catalog=J.array(),lifted_fields=J.object()}
    for _,name in ipairs{'type','representation','left','right','element_type','scalar_type','declared_parent'} do data[name]=reference(owner[name]) end
    for _,name in ipairs{'operation','literal_identity','view','group_result','row_fields','enumerated','physical','masked_fields','imported_fields'} do data[name]=owner[name] end
    for i,decl in ipairs(owner.catalog or {}) do data.catalog[i]=expression_signature(D.state(decl)) end
    for name,decl in pairs(owner.lifted_fields or {}) do data.lifted_fields[name]=expression_signature(D.state(decl)) end
    signature.owner=data
    return N.identity('sdk-dimension',signature,false)
  end
  if D.is_expr(value) then local st=D.state(value);if st.declaration and st.native_id then return N.identity('sdk-declaration',{project=project_id(st.project),id=st.native_id},false) end;return N.identity('sdk-expression',expression_signature(st),false) end
  if E.is_metric(value) then return N.identity('sdk-metric',E.state(value).native_id,false) end
  if D.is_value(value) then local st=D.fact_state(value);return N.identity('sdk-fact',{type=S.state(st.type).key,value=N.scalar(st.value)},false) end
  if type(value)=='function' then
    if ids[value] then return ids[value] end
    if path and path:sub(1,9)=='#lexical:' then return N.request{operation='allocate'} end
    local saved=functions[value]
    if saved and saved.restored then return assert(ids[value]) end
    local native_id=NS.function_id(value)
    local info=debug.getinfo(value,'S')
    -- Export selectors identify logical callables across body/line edits.
    -- The file dependency still invalidates their old applications first.
    local signature=path and {module=path:sub(1,8)~='@module:' and registry_module or nil,path=path,source=info.source} or {native_id=assert(native_id)}
    return N.identity('sdk-function',signature,false)
  end
  if type(value)=='string' or type(value)=='number' or type(value)=='boolean' then return N.identity('sdk-literal',value,false) end
  if require('typeql.util').is_plain(value) and path and path:sub(1,9)~='#lexical:' then return N.identity('sdk-group',{module=path:sub(1,8)~='@module:' and registry_module or nil,path=path},false) end
  return ids[value] or N.request{operation='allocate'}
end
function M.callable_record(value,path,id,reference)
  local spec
  local saved=functions[value]
      if saved and saved.restored then
        spec={};for name,item in pairs(saved) do if name~='bound' and name~='compiled_source' then spec[name]=item end end
      else
      local info=debug.getinfo(value,'Su')
      local parameters=J.array();for i=1,info.nparams do parameters[i]=debug.getlocal(value,i) end
      spec={kind='Function',selector=assert(path,'a callable needs an exported selector'),path=assert(info.source:match('^@(.+)$'),'native functions cannot be model exports'),line=math.max(1,info.linedefined),last=math.max(1,info.lastlinedefined),parameters=parameters,vararg=info.isvararg}
      spec.native_id=NS.function_id(value) or id;NS.restore_function(value,spec.native_id)
      local metadata=require('typeql.function_metadata')
      spec.fallbacks=J.object();for _,name in ipairs(parameters) do spec.fallbacks[name]=metadata.has_fallback(value,name) end
      spec.documentation=metadata.get(value)
      spec.upvalues=J.array();spec.captures=J.array();spec.literals=J.object();spec.module_callable=module_callables[value]==true;spec.module_name=module_names[value]
      local standard={}
      for name,loaded in pairs(package.loaded) do if name=='typeql' or name:match('^typeql%.') or name=='os' or name=='io' or name=='math' or name=='string' or name=='table' or name=='debug' or name=='coroutine' or name=='utf8' then standard[loaded]=true end end
      for i=1,info.nups do
        local name,upvalue=debug.getupvalue(value,i);spec.upvalues[#spec.upvalues+1]=name
        if name~='_ENV' then
          local kind=type(upvalue)
          if module_ids[upvalue] then spec.captures[#spec.captures+1]=module_ids[upvalue];if module_bindings[upvalue]==false and not spec.module_callable then spec.opaque=true end
          elseif kind=='string' or kind=='number' or kind=='boolean' or kind=='nil' then spec.literals[name]=upvalue==nil and J.null or upvalue
          elseif not standard[upvalue] then
            local ok,capture=pcall(reference,upvalue,(path or '')..'.#capture:'..name)
            if ok then if capture~=id then spec.captures[#spec.captures+1]=capture end else spec.opaque=true end
          end
        end
      end
      local path=spec.path
      if not callable_indexes[path] then callable_indexes[path]=D.scope.binding_index(path).functions or {} end
      local binding
      for _,candidate in ipairs(callable_indexes[path]) do
        if candidate.first==spec.line and candidate.last==spec.last then
          if binding then binding=false;break end
          binding=candidate
        end
      end
      if binding then spec.binding={start=binding.start,['end']=binding['end'],offset=binding.offset,method=binding.method} end
      end
      if not (saved and saved.restored) then functions[value]=spec end
  return spec
end
local function published_reference(value,reuse_known)
  local declarations=package.loaded['typeql.runtime.declarations']
  return declarations and declarations.symbol(value) or ids[value] and N.same_store(ids[value]) and
    (reuse_known and not dirty_values[value] or S.is(value) and not D.stored_owner(value)) and ids[value]
end
function M.publish(value,selector,reuse_known)
  local symbol=published_reference(value,reuse_known);if symbol then return symbol end
  -- Flush pending expression types before recording legacy facade identities.
  local owner=D.stored_owner(value) or D.is_expr(value) and D.state(value)
  N.request{operation='storage',method='flush',project=owner and project_id(owner.project)}
  local seen={}
  local pending=J.array()
  local function flush_definitions()
    if #pending==0 then return end
    N.request{operation='storage',method='definitions_put',definitions=pending}
    pending=J.array()
  end
  local identities={}
  local function identify(value,path)
    local symbol=published_reference(value);if symbol then return symbol end
    if value==nil then return definition_id(nil,path) end
    if identities[value] then return identities[value] end
    local id=definition_id(value,path,identify)
    identities[value]=id
    return id
  end
  local save
  local function ref(value,path) if value~=nil then return save(value,path) end end
  local function refs(values,path)
    local result=J.object()
    for _,name in ipairs(sorted(values or {})) do result[key(name)]=save(values[name],path and (path..'.'..tostring(name))) end
    return result
  end
  local function links(values)
    local result=J.array();for i,v in ipairs(values or {}) do result[i]=save(v) end;return result
  end
  local function bools(values)
    local out=J.object();for k,v in pairs(values or {}) do out[k]=v==true end;return out
  end
  save=function(value,path)
    local symbol=published_reference(value,reuse_known);if symbol then return symbol end
    if seen[value] then return seen[value] end
    local id=identify(value,path)
    if value~=nil then seen[value]=id end
    if type(value)=='table' or type(value)=='function' then ids[value]=id;restored[id]=value end
    if S.is(value) and not D.stored_owner(value) then return id end
    local spec
    if S.is(value) then
      local st=S.state(value)
      -- Ensure every referenced type has a durable native row before publishing.
      S.request('restore',value)
      spec={kind='Dimension',key=st.key,name=S.name(value),named=st.name~=nil,definition=st.name and location(st.definition) or nil,description=st.description,alias=st.alias_of~=nil,filtered=st.filtered==true,literal_variants=st.literal_variants}
      spec.presentation_keys=presentation_keys(value)
      spec.shape=type_shape(st,save)
      local own=assert(D.stored_owner(value),'unowned types publish through native facades')
      local owner={masked_fields=own.masked_fields and bools(own.masked_fields),imported_fields=own.imported_fields and bools(own.imported_fields),lifted_fields=J.object(),catalog=links(own.catalog)}
      for _,name in ipairs{'project','type','value','representation','left','right','element_type','scalar_type','declared_parent'} do owner[name=='type' and 'dtype' or name]=ref(own[name]) end
      for _,name in ipairs{'operation','literal_identity','view','group_result','row_fields','enumerated','physical'} do owner[name]=own[name] end
      for name,decl in pairs(own.lifted_fields or {}) do owner.lifted_fields[name]=save(decl) end
      spec.owner=owner
      local state=T.peek(value)
      if state then
        local meta={name=state.name,base=ref(state.base),parent=ref(state.parent),properties=J.object()}
        for name,property in pairs(state.properties) do
          local p=require('typeql.contract').state(property)
          meta.properties[name]={source=save(p.source_type),returns=save(p.returns),unique=p.unique==true,unused=p.unused==true,doc=p.doc}
        end
        spec.metadata=meta
      end
    elseif D.is_expr(value) then
      local st=D.state(value);if st.declaration then D.sync_declarations(st.project) end
      local syntax={value=E.state(st.value).native_id,dtype=save(st.type),project=ref(st.project),source=ref(st.source),domain=ref(st.domain),
        native_id=st.native_id,name=st.name,internal=st.internal,doc=st.doc,definition=location(st.definition),
        declaration=st.declaration==true,identity=st.identity==true,inverse=st.inverse==true,formula=st.formula~=nil and st.formula~=false,
        imported=st.imported==true,result_local=st.result_local==true}
      syntax.decl=ref(st.decl);syntax.identity_owner=ref(st.identity_owner);syntax.component=ref(st.component);syntax.components=links(st.components)
      if st.projection then syntax.projection=J.object();for name,field in pairs(st.projection) do syntax.projection[name]=save(field) end end
      spec={kind='Expression',syntax=syntax}
    elseif E.is_metric(value) then
      local st=E.state(value)
      spec={kind='Metric',native_id=st.native_id,project=ref(st.project)}
    elseif D.is_value(value) or rawequal(value,D.null) then
      local st=D.fact_state(value) or {type=S.Null,value=J.null};spec={kind='Fact',dtype=save(st.type),value=N.scalar(st.value)}
    elseif type(value)=='function' then
      spec=M.callable_record(value,path,id,ref)
    elseif require('typeql.util').is_plain(value) then
      spec={kind='Group',members=refs(value,path)}
    elseif value==nil or type(value)=='string' or type(value)=='number' or type(value)=='boolean' then
      spec={kind='Literal',value=value==nil and J.null or value}
    else error('unsupported SDK export '..tostring(path)..': '..type(value)) end
    if value~=nil then dirty_values[value]=nil end
    pending[#pending+1]={id=id,definition=spec,reference_only=spec.kind=="Group"}
    if #pending>=128 then flush_definitions() end
    return id
  end
  local ok,result=pcall(save,value,selector)
  if ok then
    flush_definitions()
    N.request{operation='storage',method='flush'}
    local publication=J.array();for _,id in pairs(seen) do publication[#publication+1]=id end
    N.request{operation='storage',method='definitions_seal',ids=publication}
  end
  if not ok then error(result,0) end
  return result
end
function M.forget(value) local id=ids[value];if id then restored[id]=nil end end
-- A saved constructor returns declared handles. Semantic projections remain
-- deferred until an explicit query asks for them, just as for fresh records.
function M.get_reference(id,seen,target)
  seen=seen or {};if seen[id] and not target then return seen[id] end
  local spec=N.request{operation='storage',method='definition_get',id=id}
  local records=require('typeql.runtime.declarations')
  local value,project
  local function get(id) return clean(id) and M.get_reference(id,seen) end
  if spec.kind=='Group' then
    value=group(spec.members,nil,get);seen[id]=value
  elseif spec.kind=='Namespace' then
    project=get(spec.project)
    value=NS.project(project).spaces[spec.name] or NS.restore{project=project,name=spec.name,id=spec.native_id,
      imports=spec.imports,definitions=spec.definitions,title=clean(spec.title),description=clean(spec.description),layer=clean(spec.layer),values={}}
    seen[id]=value
    NS.state(value).definitions=spec.definitions
    NS.state(value).values=group(spec.members,function(name,member) NS.restore_member(value,name,member) end,get)
  elseif spec.kind=='Dimension' and clean(spec.owner) and clean(spec.cell) then
    value=target or S.symbol(spec.name,nil,clean(spec.definition));seen[id]=value
    project=get(spec.owner.project)
    D.symbol_dimension(value,{project=project,type=value,representation=get(spec.owner.representation),
      row_fields=spec.owner.row_fields,catalog={value},declared_fields=clean(spec.owner.declared_fields)})
    if clean(spec.definition) then D.scope.restore(value,{kind='dimension',dimension=value,name=spec.name,definition=spec.definition}) end
  elseif spec.kind=='Expression' and clean(spec.cell) then
    project=get(spec.syntax.project)
    value=D.symbol_expression(project);seen[id]=value
    local state=D.state(value)
    for _,name in ipairs{'native_id','name','doc','definition','declaration','identity','inverse','formula','imported','result_local'} do rawset(state,name,clean(spec.syntax[name])) end
  elseif spec.kind=='Metric' and clean(spec.cell) then
    project=get(spec.project);value=E.raw_reference(project);seen[id]=value
  else return M.get(id) end
  records.restore(value,id,spec,project,true)
  return value
end
function M.get(id,implementation,target)
  local cached=restored[id]
  if cached and not target then
    return cached
  end
  local spec=N.request{operation='storage',method='definition_get',id=id,implementation=implementation==true}
  local declarations=package.loaded['typeql.runtime.declarations']
  local recorded=target or declarations and declarations.record(spec._record)
  local function get(id) return clean(id) and M.get(id) end
  local function members(values)
    return group(values,nil,function(id) return M.get(id,implementation) end)
  end
  local value
  if spec.kind=='Error' then
    value=D.failed_expression(spec.project~=0 and get(spec.project) or nil,clean(spec.definition),spec.message,recorded)
  elseif spec.kind=='LexicalMap' then value=group(spec.members,nil,function(value) return decode_scope(value) end)
  elseif spec.kind=='Project' then
    if recorded then P.resolve(recorded,spec.native_id);restored[id]=recorded;declarations.restore(recorded,id,spec);return recorded end
    local existing=P.from_engine(spec.native_id)
    if existing then restored[id]=existing;declarations.restore(existing,id,spec);return existing end
    value=P.restore(spec.native_id,spec);restored[id]=value
    declarations.restore(value,id,spec)
    local ps=D.project_state(value)
    ps.by_key=setmetatable({}, {__mode='v'})
    ps.handles=setmetatable({}, {__mode='v',__index=function(_,native_id)
      local target=spec.declarations[tostring(native_id)]
      if target~=J.null then return M.get(target) end
    end})
    ps.declarations=group(spec.declaration_members)
    local project_state=P.state(value)
    project_state.models=group(spec.models)
    local namespaces=NS.project(value)
    namespaces.spaces=group(spec.namespaces)
    namespaces.order={}
    for i,name in ipairs(spec.namespace_order) do namespaces.order[i]=name end
  elseif spec.kind=='Group' then
    value=members(spec.members);restored[id]=value
    if spec.members['s:project'] then value.project=M.get(spec.members['s:project']) end
  elseif spec.kind=='Namespace' then
    if recorded then NS.state(recorded).id=spec.native_id;restored[id]=recorded;declarations.restore(recorded,id,spec,M.get(spec.project));return recorded end
    local project=M.get(spec.project)
    local st={id=spec.native_id,project=project,name=spec.name,imports=spec.imports,values={},definitions=spec.definitions,
      title=clean(spec.title),description=clean(spec.description),layer=clean(spec.layer)}
    value=NS.restore(st);restored[id]=value
    declarations.restore(value,id,spec,project)
    st.values=group(spec.members,function(name,member) NS.restore_member(value,name,member) end)
  elseif spec.kind=='Dimension' then
    local declared=recorded and D.stored_owner(recorded)
    local canonical=S.from_key(spec.key)
    value=S.restore(spec.key,{name=spec.named and spec.name or nil,definition=clean(spec.definition),description=clean(spec.description),alias=spec.alias,
      isolate=clean(spec.shape)~=nil or clean(spec.owner)~=nil or D.stored_owner(S.from_key(spec.key))~=nil})
    if recorded then S.bind_symbol(recorded,value);value=recorded end
    restored[id]=value
    local shape=clean(spec.shape)
    if shape then
      local state=S.state(value)
      for _,name in ipairs{'parent','left','right','primitive'} do if clean(shape[name]) then state[name]=M.get(shape[name]) end end
      if clean(shape.negated) then state.value=M.get(shape.negated) end
      if clean(shape.parts) then state.parts={};for i,id in ipairs(shape.parts) do state.parts[i]=M.get(id) end end
      if clean(shape.fields) then state.fields={};for i,field in ipairs(shape.fields) do state.fields[i]={name=field.name,type=M.get(field.dtype),path=clean(field.path)} end end
    end
    -- Stored shape preserves component aliases, but an identical unowned shape
    -- must retain the canonical Lua handle already used by callers.
    if not recorded and not spec.alias and not clean(spec.canonical) and not clean(spec.owner)
      and not D.stored_owner(canonical) and same_type_shape(canonical,value) then
      S.state(canonical).definition=S.state(value).definition
      S.state(canonical).description=S.state(value).description
      value=canonical;restored[id]=value
    end
    if clean(spec.canonical) then S.restore_canonical(value,M.get(spec.canonical))
    elseif not spec.alias then S.restore_canonical(value) end
    S.state(value).filtered=spec.filtered;S.state(value).literal_variants=clean(spec.literal_variants)
    local st=clean(spec.owner)
    if st then
      local owner={graph_revision=declared and declared.graph_revision,contracts=declared and declared.contracts,definition=st.physical==true and clean(spec.definition) or nil}
      for _,name in ipairs{'project','dtype','value','representation','left','right','element_type','scalar_type','declared_parent'} do owner[name=='dtype' and 'type' or name]=get(st[name]) end
      for _,name in ipairs{'operation','literal_identity','view','group_result','row_fields','enumerated','physical'} do owner[name]=clean(st[name]) end
      owner.masked_fields=clean(st.masked_fields);owner.imported_fields=clean(st.imported_fields);owner.declared_fields=clean(st.declared_fields)
      local catalog=J.object();for i,id in ipairs(st.catalog) do catalog['n:'..i]=id end
      owner.catalog=group(catalog)
      local catalog_ids={};for _,id in ipairs(st.catalog) do catalog_ids[id]=true end
      owner.catalog_members=setmetatable({}, {__index=function(_,decl) return (not owner.view or owner.row_fields) and catalog_ids[ids[decl]] or false end})
      local lifted=J.object();for name,id in pairs(st.lifted_fields) do lifted['s:'..name]=id end
      owner.lifted_fields=group(lifted)
      D.restore_owner(value,owner,id)
      if #st.catalog>0 then D.scope.export(value,owner.catalog,function(name)
        local rows=N.request{operation='storage',method='definition_catalog',scope=id,name=name}
        local out={};for i,id in ipairs(rows) do out[i]=M.get(id) end;return out
      end) end
    end
    if not st and clean(spec.literal_variants) and clean(spec.definition) then D.scope.restore(value,{kind='dimension',name=spec.name,dimension=value,definition=clean(spec.definition)}) end
    local meta=clean(spec.metadata)
    if meta then
      local contract=require('typeql.contract')
      local function property(name)
        local p=meta.properties[name]
        return p and contract.new(M.get(p.source),name,declared and declared.contracts and declared.contracts[name] or contract.declare(M.get(p.returns),{unique=p.unique,unused=p.unused,doc=clean(p.doc)}))
      end
      local properties=setmetatable({}, {__index=function(_,name) return property(name) end,
        __pairs=function(self)
          local names={};for name in pairs(meta.properties) do names[name]=true end;for name in next,self do names[name]=true end
          local name;return function() name=next(names,name);if name then return name,rawget(self,name) or property(name) end end
        end})
      T.restore_metadata(value,{name=meta.name,base=get(meta.base),parent=get(meta.parent),properties=properties})
    end
  elseif spec.kind=='Metric' then
    get(spec.project)
    value=E.from_engine(spec.native_id);restored[id]=value
  elseif spec.kind=='Expression' then
    local st=spec.syntax
    local state={}
    for _,name in ipairs{'project','dtype','source','domain'} do state[name=='dtype' and 'type' or name]=get(st[name]) end
    state.value=E.from_engine(st.value)
    state.decl=declarations and declarations.record(clean(st.decl_reference)) or get(st.decl);state.identity_owner=get(st.identity_owner);state.component=get(st.component);state.components={}
    state.member_namespace=clean(st.member_namespace);state.namespace_receiver=get(st.namespace_receiver)
    state.raw_call=clean(st.raw_call)
    for i,id in ipairs(st.components) do state.components[i]=M.get(id) end
    if clean(st.projection) then state.projection={};for name,id in pairs(st.projection) do state.projection[name]=M.get(id) end end
    for _,name in ipairs{'native_id','name','internal','doc','definition','declaration','identity','inverse','formula','imported','result_local'} do state[name]=clean(st[name]) end
    value=D.restore_expression(state,recorded);restored[id]=value
  elseif spec.kind=='Function' then
    value=function(...) return M.invoke(value,...) end
    restored[id]=value;functions[value]=spec;spec.restored=true
    NS.restore_function(value,clean(spec.native_id) or id)
    if clean(spec.documentation) then require('typeql.function_metadata').describe(value,spec.documentation) end
  elseif spec.kind=='Literal' then value=spec.value
  elseif spec.kind=='Fact' then
    local dtype=M.get(spec.dtype)
    if spec.value==J.null then value=D.null
    elseif dtype==S.Unit and spec.value=='unit' then value=D.unit
    else value=D.value(dtype,spec.value) end
  else error('unknown SDK definition kind '..tostring(spec.kind)) end
  if type(value)=='table' or type(value)=='function' then ids[value]=id;restored[id]=value;if clean(spec.cell) and (spec.kind~='Dimension' or clean(spec.owner)) then declarations.restore(value,id,spec) end end
  return value
end
function M.function_info(value) return functions[value] end
local function known_id(value)
  local alias=scope_aliases[value]
  if alias and alias.unchanged() then value=alias.source end
  return ids[value]
end
M.known_id=known_id
function M.address(value)
  local root=current_registry and ids[current_registry]
  local target=known_id(value)
  if not root or not target then return nil end
  local paths=N.request{operation='storage',method='definition_addresses',root=root,target=target}
  return paths[1]
end
function M.visible(value,name,types)
  local id=known_id(value)
  if not id then return nil end
  local entries=N.request{operation='storage',method='definition_visible',scope=id,name=name,types=types}
  if entries==J.null then return nil end
  return entries
end
function M.scope_alias(value,source,unchanged) scope_aliases[value]={source=source,unchanged=unchanged} end
function M.restore_names(path,name)
  local session=package.loaded['typeql.lsp.session']
  if session and session.executing(path) then return end
  for _,id in ipairs(N.request{operation='storage',method='declarations_get',path=path,name=name}) do M.get(id) end
end
local scope_modules
function M.begin_scopes() scope_maps=setmetatable({}, {__mode='k'});scope_modules=nil end
-- Lexical bindings contain SDK references and small literal/module bindings,
-- never a serialized VM, closure or arbitrary metatable.
function M.save_scope(path,offset,ordinal,snapshot,inputs,return_id,last)
  local modules=scope_modules
  if not modules then
    modules={}
    for name,value in pairs(package.loaded) do
      if name=='typeql' or name:match('^typeql%.') then modules[value]={kind='Module',value=name} end
    end
    for name,value in pairs(package.loaded) do
      if (name=='typeql' or name:match('^typeql%.')) and type(value)=='table' then
        for field,member in pairs(value) do
          if type(field)=='string' and type(member)=='function' and not modules[member] then modules[member]={kind='Member',value={module=name,name=field}} end
        end
      end
    end
    scope_modules=modules
  end
  local active={}
  local function encode(value,depth)
    if value==nil or value==J.null then return {kind='Literal',value=J.null} end
    -- Captures retain data values, not a future lookup in a module whose
    -- constructor could replace the graph while this scope is being read.
    if type(value)~='function' and ids[value] then return {kind='Object',value=ids[value]} end
    if S.is(value) or D.is_expr(value) or E.is_metric(value) or P.is_project(value) or D.is_value(value) then
      return {kind='Object',value=M.publish(value,'',true)}
    end
    if module_bindings[value] then return module_bindings[value] end
    if ids[value] then return {kind='Object',value=ids[value]} end
    local alias=scope_aliases[value]
    if alias and alias.unchanged() and ids[alias.source] then return {kind='Object',value=ids[alias.source]} end
    if modules[value] then return modules[value] end
    if scope_maps[value] then return {kind='Map',value=scope_maps[value]} end
    local kind=type(value)
    if kind=='function' then
      local info=debug.getinfo(value,'S')
      if info.what=='Lua' and info.source:sub(1,1)=='@' then
        return {kind='Object',value=M.publish(value,'#lexical:'..info.source..':'..info.linedefined..':'..info.lastlinedefined,true)}
      end
      return nil
    end
    if kind=='string' or kind=='boolean' or kind=='number' and value==value and math.abs(value)~=math.huge then return {kind='Literal',value=value} end
    if kind~='table' or not require('typeql.util').is_plain(value) or active[value] or depth>3 then return nil end
    active[value]=true
    local members=J.object()
    for name,child in pairs(value) do
      if type(name)=='string' or type(name)=='number' then
        local encoded=encode(child,depth+1)
        if not encoded then active[value]=nil;return nil end
        members[key(name)]=encoded
      else active[value]=nil;return nil end
    end
    active[value]=nil
    local id=N.request{operation='storage',method='lexical_map_put',members=members}
    scope_maps[value]=id
    return {kind='Map',value=id}
  end
  local bindings=J.object()
  local locals=snapshot.__typeql_locals or {}
  for name,value in pairs(snapshot) do
    if name~='__typeql_locals' and name~='__typeql_lsp_probe' and name~='_ENV' then
      local encoded=encode(value,0)
      if encoded then bindings[name]={value=encoded,['local']=locals[name]==true,container=encoded.kind=='Object' and require('typeql.util').is_plain(value) or nil} end
    end
  end
  for name in pairs(locals) do
    if rawget(snapshot,name)==nil and name~='_ENV' then bindings[name]={value={kind='Literal',value=J.null},['local']=true} end
  end
  return N.request{operation='storage',method='lexical_put',path=path,offset=offset,ordinal=ordinal,bindings=bindings,inputs=inputs,return_id=return_id~=false,last=last==true}
end
decode_scope=function(value)
    if value.kind=='Object' then return M.get(value.value)
    elseif value.kind=='Module' then return runtime_require(value.value)
    elseif value.kind=='Member' then return runtime_require(value.value.module)[value.value.name]
    elseif value.kind=='Literal' then return clean(value.value)
    elseif value.kind=='Map' then return M.get(value.value)
    end
    error('invalid lexical binding')
end
function M.load_scope(path,offset)
  local result={}
  for ordinal=1,8 do
    local bindings=N.request{operation='storage',method='lexical_get',path=path,offset=offset,ordinal=ordinal}
    if bindings==J.null then break end
    local values,locals,loaded={},{},{}
    for name,binding in pairs(bindings) do
      if binding['local'] then locals[name]=true end
    end
    local function lookup(name)
      if loaded[name] then return rawget(values,name) end
      local binding=bindings[name]
      if not binding then return runtime_environment[name] end
      -- Decode only the requested binding. Module callbacks must capture their
      -- executing scope rather than the document's inspected lexical override.
      local value=D.scope.with_bound(decode_scope,binding.value)
      loaded[name]=true;rawset(values,name,value)
      return value
    end
    values.__typeql_locals=locals
    result[#result+1]=setmetatable(values,{__index=function(_,name) return lookup(name) end,__pairs=function()
      for name in pairs(bindings) do lookup(name) end
      return next,values,nil
    end})
  end
  return result
end
local bind_callable
function M.load(module,loader,force,publication)
  if not os.getenv('TYPEQL_STORE_FILE') and not os.getenv('TYPEQL_ROOT') or os.getenv('TYPEQL_STORE_FILE')==':memory:' then return N.model_factory(function() return (loader or require)(module)() end,publication) end
  registry_module=module
  registry_publication=publication
  registry_loader=loader or require
  local id=not force and N.request{operation='storage',method='registry_get',selector=module} or J.null
  if id~=J.null then
    registry_loader(module)
    id=N.request{operation='storage',method='registry_get',selector=module}
    if id~=J.null then
      N.request{operation='catalog',method='restore'}
      current_registry=M.get(id)
      ready_registries[current_registry]=true;return current_registry
    end
  end
  id=not force and N.request{operation="storage",method="registry_get",selector=module} or J.null
  if id~=J.null then
    registry_loader(module)
    id=N.request{operation='storage',method='registry_get',selector=module}
    if id~=J.null then N.request{operation="catalog",method="restore"};current_registry=M.get(id);ready_registries[current_registry]=true;return current_registry end
  end
  local previous_inputs=N.request{operation="storage",method="registry_inputs",selector=module}
  if #previous_inputs>0 then M.factory_fallback={reason="factory inputs require execution",inputs=previous_inputs} end
  M.built=true
  -- A calling document consumes the registry result. Its own observations
  -- must not become inputs of the factory's construction scopes.
  local factory_id
  current_registry=with_inputs_mode(true,N.model_factory,function()
    local factory=registry_loader(module)
    factory_id=ids[factory]
    return factory()
  end,publication)
  registry_inputs=last_inputs
  if publication==false then return current_registry end
  local id=M.publish(current_registry,'')
  N.request{operation='storage',method='registry_put',selector=module,id=id,inputs=registry_inputs,factory_id=factory_id}
  return current_registry
end
function M.model_inputs() return registry_inputs end
function M.is_restored(registry) return ready_registries[registry]==true end
-- Retained DSL reconstruction, removed with closure replay in steps 4/5.
-- syntax.callable_bindings returns exactly one AST function expression.
local function compile_callable(expression,names,values,environment,path,line)
  for _,name in ipairs(names) do if not name:match('^[%a_][%w_]*$') then return nil end end
  local loaded_chunk=load(string.rep('\n',line-1)..'return function('..table.concat(names,',')..') return '..expression..' end','@'..path,'t',environment)
  if not loaded_chunk then return nil end
  local make_target=loaded_chunk()
  local target_function=make_target(table.unpack(values,1,#names))
  return target_function
end
bind_callable=function(spec)
  if spec.bound then return spec.bound end
  local compiler=clean(spec.compiler)
  local binding=compiler and clean(compiler.binding) or clean(spec.binding)
  if compiler and type(compiler.source)=='string' then
    D.scope.set_source(spec.path,compiler.source)
    N.request{operation='storage',method='runtime_source',path=spec.path,source=compiler.source}
  end
  if not binding then
    -- A same-line nested function may share its parent's range. Conservatively
    -- match saved names and capture count; ambiguous candidates fail closed.
    local expected={}
    for _,name in ipairs(spec.upvalues or {}) do
      if not name:match('^[%a_][%w_]*$') then return nil,'invalid saved upvalue name' end
      if name~='_ENV' then expected[#expected+1]=name end
    end
    for _,candidate in ipairs(D.scope.binding_index(spec.path).functions or {}) do
      if candidate.first==spec.line and candidate.last==spec.last then
        local matches=true
        for _,name in ipairs(expected) do
          if not candidate.expression:find('%f[%w_]'..name..'%f[^%w_]') then matches=false end
        end
        local scopes=matches and M.load_scope(spec.path,candidate.offset) or {}
        if matches and #scopes~=1 then return nil,'ambiguous source binding' end
        if #scopes==1 then
          for _,name in ipairs(expected) do
            if not scopes[1].__typeql_locals[name] then return nil,'ambiguous source binding' end
          end
          local names={}
          for name in pairs(scopes[1].__typeql_locals) do
            if not name:match('^[%a_][%w_]*$') then return nil,'ambiguous source binding' end
            if name~='_ENV' then names[#names+1]=name end
          end
          table.sort(names)
          -- Force one _ENV capture so the metadata count has a known baseline.
          -- This declaration is compiled only; the candidate body never runs.
          local label='__typeql_candidate_environment'
          while candidate.expression:find(label,1,true) do label=label..'_' end
          local at=#candidate.expression-(candidate['end']-candidate.body_start)
          if candidate.expression:sub(1,at):find('%f[%w_]_ENV%f[^%w_]') then return nil,'ambiguous source binding' end
          local expression=candidate.expression:sub(1,at)..';local '..label..'=_ENV;'..candidate.expression:sub(at+1)
          local ok,probe=pcall(compile_callable,expression,names,{},runtime_environment,spec.path,1)
          if ok and type(probe)=='function' and debug.getinfo(probe,'u').nups==#expected+1 then
            if binding then return nil,'ambiguous source binding' end
            binding=candidate
          end
        end
      end
    end
  end
  if not binding then return nil,'no source binding' end
  local scopes=M.load_scope(spec.path,binding.offset)
  -- Multiple executions of a declaration need an occurrence discriminator.
  -- Fall back rather than bind a closure to another loop iteration's values.
  if #scopes~=1 then return nil,'lexical scopes: '..#scopes end
  local environment=scopes[1]
  local present=environment.__typeql_locals
  -- Decode captures exclusively from saved lexical_get records, then preserve
  -- them as locals so closures created by the target retain their upvalue names.
  local names,values={},{}
  for _,name in ipairs(spec.upvalues or {}) do
    if name~='_ENV' then
      if not present[name] then return nil,'missing saved upvalue '..name end
      names[#names+1]=name;values[#names]=environment[name]
    end
  end
  environment.require=function(name)
    if name==registry_module then return function(options)
      if options~=nil then return registry_loader(name)(options) end
      return current_registry
    end end
    return (registry_loader or runtime_require)(name)
  end
  D.scope.bind_environment(environment)
  N.observe(spec.path)
  local expression,selected
  for _,candidate in ipairs(D.scope.binding_index(spec.path).functions or {}) do
    if candidate.start==binding.start and candidate['end']==binding['end'] and candidate.method==binding.method then expression=candidate.expression;selected=candidate;break end
  end
  if not expression then return nil end
  if instrument_callable and selected then expression=instrument_callable(expression,spec.path,selected,environment) end
  local ok,fn=pcall(compile_callable,expression,names,values,environment,spec.path,compiler and compiler.line or spec.line)
  if not ok or type(fn)~='function' then return nil end
  spec.bound=fn
  NS.restore_function(fn,clean(spec.native_id))
  return fn
end
function M.fresh_call(fn,...)
  local spec=functions[fn]
  if spec and spec.module_callable then return M.invoke(fn,...) end
  if spec and spec.restored then return D.scope.with_bound(assert(bind_callable(spec),'saved callable environment is unavailable'),...) end
  return fn(...)
end
function M.model_changed(value)
  if value then dirty_values[value]=true end
  if current_registry and not publishing then model_dirty=true end
end
function M.wrap_module(value,source,seen)
  seen=seen or {}
  if type(value)=='function' then
    if seen[value] then return seen[value] end
    local id=assert(ids[value])
    local wrapper;wrapper=function(...) return M.invoke(wrapper,...) end
    seen[value]=wrapper
    local spec={};for name,field in pairs(assert(functions[value])) do spec[name]=field end
    spec.restored=true;spec.bound=value;spec.compiled_source=source;functions[wrapper]=spec;ids[wrapper]=id
    restored[id]=wrapper
    module_ids[wrapper]=module_ids[value];module_bindings[wrapper]=module_bindings[value]
    return wrapper
  elseif require('typeql.util').is_plain(value) then
    seen=seen or {};if seen[value] then return value end;seen[value]=true
    for name,child in pairs(value) do value[name]=M.wrap_module(child,source,seen) end
  elseif NS.state(value) and NS.state(value).values then
    for name,child in pairs(NS.state(value).values) do
      local wrapped=M.wrap_module(child,source,seen)
      NS.state(value).values[name]=wrapped;NS.restore_member(value,name,wrapped)
    end
  end
  return value
end
function M.flush()
  publishing=true
  if registry_publication==false or not model_dirty or not registry_module then publishing=false;return end
  local changed={};for value in pairs(dirty_values) do changed[#changed+1]=value end
  for _,value in ipairs(changed) do M.publish(value,nil,true) end
  publishing=false;model_dirty=false
end
function M.invoke(fn,...)
  require('typeql.runtime.declarations').materialize(fn)
  local spec=assert(functions[fn],'missing exported callable definition')
  local args=table.pack(...)
  local arguments=J.array()
  local active={}
  local function argument(value)
    if type(value)=='table' and (D.is(value) or E.is_metric(value) or P.is_project(value)) then
      return {kind='Object',value=spec.module_callable and require('typeql.runtime.declarations').reference(value) or assert(ids[value],'unpublished callable argument')}
    elseif value~=J.null and type(value)=='table' then
      local mt=getmetatable(value)
      assert(require('typeql.util').is_plain(value) or type(mt)=='table' and mt.__typeql_json_kind,'runtime arguments need a fresh callable invocation')
      assert(not active[value],'cyclic callable arguments');active[value]=true
      local is_array=#value>0 or getmetatable(value) and getmetatable(value).__typeql_json_kind=='array'
      local out=is_array and J.array() or J.object()
      if is_array then
        for key in pairs(value) do assert(type(key)=='number' and key%1==0 and key>=1 and key<=#value,'mixed table arguments need a fresh invocation') end
        for i=1,#value do out[i]=argument(value[i]) end
      else for name,v in pairs(value) do assert(type(name)=='string','callable option names must be strings');out[name]=argument(v) end end
      active[value]=nil;return {kind=is_array and 'List' or 'Map',value=out}
    end
    assert(value==nil or value==J.null or type(value)=='string' or type(value)=='number' or type(value)=='boolean','unsupported callable argument')
    return {kind='Literal',value=value==nil and J.null or value}
  end
  local serializable=pcall(function() for i=1,args.n do arguments[i]=argument(args[i]) end end)
  if spec.module_callable then
    local name=assert(clean(spec.module_name),'missing callable module')
    assert(module_loader,'module loader is unavailable')(name);spec=assert(functions[fn])
    local memo=N.request{operation='storage',method='constructor_get',function_id=assert(ids[fn]),arguments=arguments,
      reason=not serializable and 'closure or unsupported argument' or nil}
    if memo.hit then
      local values,seen={},{}
      M.constructor_memo_hits=(M.constructor_memo_hits or 0)+1
      for _,handle in ipairs(memo.handles) do local value=args;for _,key in ipairs(handle.path) do value=value[key] end;seen[handle.id]=value end
      for _,handle in ipairs(memo.handles) do if handle.refresh then M.get_reference(handle.id,seen,seen[handle.id]) end end
      for _,id in ipairs(memo.namespaces) do M.get_reference(id,seen) end
      for i,id in ipairs(memo.results) do values[i]=clean(M.get_reference(id,seen)) end
      return table.unpack(values,1,#memo.results)
    end
    local outcome=table.pack(xpcall(function()
      local target,unavailable=bind_callable(spec)
      if unavailable=='ambiguous source binding' then error(unavailable,0) end
      if not target then
        module_loader(name,true)
        -- Execution publishes a fresh wrapper. Resolve that implementation by
        -- its existing definition identity rather than mutating the old alias.
        spec=assert(functions[restored[ids[fn]]],'module callable is unavailable')
        target=assert(spec.bound,'module implementation is unavailable')
      end
      if spec.compiled_source then
        D.scope.set_source(spec.path,spec.compiled_source)
        N.request{operation='storage',method='runtime_source',path=spec.path,source=spec.compiled_source}
      end
      local barriers=N.transport_totals().construction_barriers
      local values=table.pack(with_inputs_mode(false,function(...)
        M.executed_constructors=(M.executed_constructors or 0)+1
        N.request{operation='storage',method='definition_observe',id=assert(ids[fn])}
        return D.scope.with_origin(spec.path,spec.line,target,...)
      end,table.unpack(args,1,args.n)))
      if memo.key and N.transport_totals().construction_barriers~=barriers then
        N.request{operation='storage',method='constructor_cancel',key=memo.key}
        N.request{operation='storage',method='constructor_get',reason='semantic query during constructor'}
        memo.key=nil
      end
      if memo.key then
        local results=J.array()
        for i=1,values.n do results[i]=M.publish(values[i],'@constructor:'..memo.key..':'..i,true) end
        N.request{operation='storage',method='constructor_put',key=memo.key,results=results}
      end
      return table.unpack(values,1,values.n)
    end,function(failure) return failure end))
    if not outcome[1] then
      if memo.key then pcall(N.request,{operation='storage',method='constructor_cancel',key=memo.key}) end
      error(outcome[2],0)
    end
    return table.unpack(outcome,2,outcome.n)
  end
  if serializable then
    local id=N.request{operation='storage',method='application_get',function_id=assert(ids[fn]),arguments=arguments}
    if id~=J.null then
      return M.get(id)
    end
  end
  -- Compile only this callable against durable lexical SDK/literal bindings.
  -- Unsupported closure environments use the explicit fresh-owner fallback.
  local target=fn
  local result,unavailable
  result=with_inputs_mode(false,function(...)
    if spec.restored then
      target,unavailable=bind_callable(spec)
      if not target then unavailable=unavailable or 'no matching source function';return end
    end
    M.executed_recipes=(M.executed_recipes or 0)+1
    if spec.restored then return D.scope.with_bound(target,...) end
    return target(...)
  end,table.unpack(args,1,args.n))
  if unavailable then
    if unavailable=='ambiguous source binding' then error(unavailable,0) end
    assert(registry_module,'saved callable environment is unavailable: '..tostring(unavailable))
    local registry=M.load(registry_module,registry_loader,true,registry_publication)
    M.factory_fallback={reason='saved callable requires a fresh owner: '..tostring(unavailable),inputs={spec.path}}
    local fresh=registry
    for name in spec.selector:gmatch('[^.]+') do fresh=assert(fresh[name],'saved callable export is unavailable') end
    assert(type(fresh)=='function' and fresh~=fn,'saved callable export is unavailable')
    return M.invoke(fresh,table.unpack(args,1,args.n))
  end
  local inputs=last_inputs
  if not serializable then return result end
  -- Query-local declarations belong to this result. Its known project and
  -- source objects remain references to the published model; recursively
  -- publishing them would grow that model and invalidate its own registry.
  -- Publishing a child also observes its declaration files. Keep those reads
  -- inside the child unit, so they cannot flatten into the factory's inputs.
  N.request{operation='storage',method='input_group_begin',isolated=true}
  local result_id=M.publish(result,"@application:"..tostring(ids[fn]),true)
  N.request{operation='storage',method='application_put',function_id=ids[fn],arguments=arguments,result=result_id,inputs=inputs}
  N.request{operation='storage',method='input_group_end'}
  return result
end
function M.recalculate(work)
  local function decode(argument)
    if argument.kind=='Literal' then return clean(argument.value)
    elseif argument.kind=='Object' then return M.get(argument.value)
    elseif argument.kind=='List' or argument.kind=='Map' then
      local out={};for key,value in pairs(argument.value) do out[key]=decode(value) end;return out
    end
    error('invalid saved application argument')
  end
  local args={}
  local ready,fn=pcall(function()
    for i,value in ipairs(work.arguments) do args[i]=decode(value) end
    return M.get(work.function_id)
  end)
  if not ready then
    -- A prerequisite can still be stale (or have been removed). Keep this
    -- recipe blocked; absence of its old facade is not a new formula error.
    local code=N.error_code(fn)
    if code=='invalid-request' and type(fn.message)=='string'
      and (fn.message:match('^missing SDK definition') or fn.message:match('^stale SDK definition')
        or fn.message:match('^missing current SDK definition')) then return false end
    error(fn,0)
  end
  return M.invoke(fn,table.unpack(args,1,#work.arguments))
end
function M.call(fn,...) if functions[fn] then return M.invoke(fn,...) end;return fn(...) end
return M
