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
local module_loader
function M.set_environment(_,_,_,physical_loader) module_loader=physical_loader end
local ids=setmetatable({}, {__mode='k'})
local restored=setmetatable({}, {__mode='v'})
local functions=setmetatable({}, {__mode='k'})
local module_wrappers={}
local named_functions=setmetatable({}, {__mode="k"})
local executing_module
function M.remember(value,id) ids[value]=id;restored[id]=value end
local function traceback(err)
  if type(err)=='table' then err.message=debug.traceback(tostring(err),2);return err end
  return debug.traceback(tostring(err),2)
end
function M.begin_request()
  module_wrappers={}
  restored=setmetatable({}, {__mode='v'})
  P.begin_request();NS.begin_request();require('typeql.runtime.declarations').begin_request();E.begin_request();S.begin_request();T.begin_request();D.scope.begin_request();require('typeql.ast').begin_request()
end
-- Weak facade metadata belongs to its live object (including CLI transport
-- handles); command environments and registries must not retain those objects.
function M.end_request()
  module_wrappers={};module_loader=nil
  D.scope.end_request()
end
local function execute_code(fn,...)
  local result=table.pack(xpcall(N.execute_code,traceback,fn,...))
  if not result[1] then error(result[2],0) end
  return table.unpack(result,2,result.n)
end
M.execute_code=execute_code
function M.execute_module(chunk,name,path,source)
  local previous=executing_module
  executing_module={name=name,source=source}
  local values=table.pack(pcall(execute_code,chunk,name,path))
  executing_module=previous
  if not values[1] then error(values[2],0) end
  return table.unpack(values,2,values.n)
end
local function clean(value)
  if value~=J.null then return value end
end
local function documentation(value)
  value=clean(value)
  return value and {description=clean(value.description)}
end
local function sorted(values)
  local keys={};for key in pairs(values) do keys[#keys+1]=key end
  table.sort(keys,function(a,b) return tostring(a)<tostring(b) end);return keys
end
local function key(value)
  assert(type(value)=='string' or type(value)=='number','definition keys must be strings or numbers')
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
local function callable_record(value,selector)
  local info=debug.getinfo(value,'Su')
  -- Parameter names are code metadata. No runtime stack locals or upvalues are read.
  local parameters=J.array();for i=1,info.nparams do parameters[i]=debug.getlocal(value,i) end
  local metadata=require('typeql.function_metadata')
  local fallbacks=J.object();for _,name in ipairs(parameters) do fallbacks[name]=metadata.has_fallback(value,name) end
  local spec={selector=selector,path=assert(info.source:match('^@(.+)$'),'native functions cannot be model exports'),
    line=math.max(1,info.linedefined),last=math.max(1,info.lastlinedefined),parameters=parameters,vararg=info.isvararg,
    fallbacks=fallbacks,documentation=metadata.get(value)}
  functions[value]=spec
  return spec
end
function M.forget(value) local id=ids[value];if id then restored[id]=nil end end
local function attach_reference(value,spec)
  if not clean(spec.cell) or spec.kind=='Dimension' and not clean(spec.owner) then return end
  local state=S.is(value) and S.state(value) or D.is_expr(value) and D.state(value) or E.is_metric(value) and E.state(value)
  if state then
    state.cell_reference=spec.cell
    state.name_reference=clean(spec.name_reference) or state.name_reference
  end
end
-- Inspection entries can be passed back as symbolic references.
function M.get_reference(id,seen,target)
  seen=seen or {};if seen[id] and not target then return seen[id] end
  local spec=N.request{operation='storage',method='definition_get',id=id}
  -- Project owners are ordinary transport handles, already restored by M.get.
  -- Reading them as deferred declarations would project every logical root again.
  local value,project
  local function get(id) return clean(id) and M.get_reference(id,seen) end
  if spec.kind=='Dimension' and clean(spec.owner) and clean(spec.cell) then
    value=target or S.symbol(spec.name,nil,clean(spec.definition));seen[id]=value
    S.state(value).name_reference=clean(spec.name_reference)
    project=M.get(spec.owner.project)
    D.symbol_dimension(value,{project=project,type=value,representation=get(spec.owner.representation),
      row_fields=spec.owner.row_fields,catalog={value},declared_fields=clean(spec.owner.declared_fields)})
    if clean(spec.definition) then D.scope.restore(value,{kind='dimension',dimension=value,name=spec.name,definition=spec.definition}) end
  elseif spec.kind=='Expression' and clean(spec.cell) then
    project=M.get(spec.syntax.project)
    value=D.symbol_expression(project);seen[id]=value
    local state=D.state(value)
    state.documentation=documentation(spec.syntax.documentation)
    state.name_reference=clean(spec.name_reference)
    for _,name in ipairs{'native_id','name','doc','definition','declaration','identity','inverse','formula','imported','result_local'} do rawset(state,name,(clean(spec.syntax[name]))) end
  elseif spec.kind=='Metric' and clean(spec.cell) then
    project=M.get(spec.project);value=D.symbol_expression(project);seen[id]=value
  else return M.get(id) end
  attach_reference(value,spec)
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
  local value
  if spec.kind=='Error' then
    value=D.failed_expression(spec.project~=0 and get(spec.project) or nil,clean(spec.definition),spec.message,recorded)
    D.state(value).name_reference=clean(spec.name_reference)
  elseif spec.kind=='Project' then
    if recorded then P.resolve(recorded,spec.native_id);restored[id]=recorded;return recorded end
    local existing=P.from_engine(spec.native_id)
    if existing then restored[id]=existing;return existing end
    value=P.restore(spec.native_id,spec);restored[id]=value
    local ps=D.project_state(value)
    ps.handles=setmetatable({}, {__mode='v',__index=function(_,native_id)
      local target=spec.declarations[tostring(native_id)]
      if target~=J.null then return M.get(target) end
    end})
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
    S.state(value).name_reference=clean(spec.name_reference)
    S.state(value).filtered=spec.filtered;S.state(value).literal_variants=clean(spec.literal_variants)
    local st=clean(spec.owner)
    if st then
      local owner={owned_source=clean(st.owned_source),contracts=declared and declared.contracts,definition=st.physical==true and clean(spec.definition) or nil}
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
    state.value=clean(st.value) and E.from_engine(st.value) or nil
    state.owned_source=clean(st.owned_source)
    state.documentation=documentation(st.documentation)
    state.name_reference=clean(spec.name_reference)
    state.decl=get(st.decl);state.identity_owner=get(st.identity_owner);state.component=get(st.component);state.components={}
    state.member_namespace=clean(st.member_namespace);state.namespace_receiver=get(st.namespace_receiver)
    state.raw_call=clean(st.raw_call)
    for i,id in ipairs(st.components) do state.components[i]=M.get(id) end
    if clean(st.projection) then state.projection={};for name,id in pairs(st.projection) do state.projection[name]=M.get(id) end end
    for _,name in ipairs{'native_id','name','internal','doc','definition','declaration','identity','inverse','formula','imported','result_local'} do state[name]=clean(st[name]) end
    value=D.restore_expression(state,recorded);restored[id]=value
  elseif spec.kind=='Literal' then value=clean(spec.value)
  elseif spec.kind=='Fact' then
    local dtype=M.get(spec.dtype)
    value=D.recorded_fact(dtype,clean(spec.value),dtype==S.Unit and spec.value=='unit')
  else error('unknown SDK definition kind '..tostring(spec.kind)) end
  if type(value)=='table' then
    ids[value]=id;restored[id]=value
    attach_reference(value,spec)
  end
  return value
end
function M.function_info(value) return functions[value] end
function M.callable_key(value) return named_functions[value] or functions[value] and functions[value].code end
local function known_id(value)
  return ids[value]
end
M.known_id=known_id
function M.load(module,loader)
  return N.model_factory(function()
    (loader or require)(module)
    local project=P.implicit()
    return {project=project,namespaces=NS.project(project).spaces}
  end,false)
end

local function module_function(key,code,target,source)
  local wrappers=module_wrappers[key.module]
  if not wrappers then wrappers={};module_wrappers[key.module]=wrappers end
  local wrapper=wrappers[key.selector]
  if not wrapper then
    wrapper=function(...) return M.invoke(wrapper,...) end
    wrappers[key.selector]=wrapper
  end
  if code or not functions[wrapper] then
    local descriptor=code or clean(N.request{operation='storage',method='module_callable',key=key})
    assert(descriptor,'exported Lua function is unavailable')
    local spec={};for name,value in pairs(descriptor) do spec[name]=value end
    spec.kind='Function';spec.code=key;spec.selector=key.selector;spec.module_callable=true;spec.module_name=key.module
    spec.restored=true;spec.bound=target;spec.compiled_source=source
    functions[wrapper]=spec
    if clean(spec.documentation) then require('typeql.function_metadata').describe(wrapper,spec.documentation) end
  end
  return wrapper
end

function M.declare_namespace_function(namespace,name,fn)
  local known=named_functions[fn] or functions[fn] and functions[fn].code
  if known then return {key=known} end
  local key={module=executing_module and executing_module.name or "",selector="namespace:"..J.encode(J.array{namespace,name})}
  local code=callable_record(fn,key.selector)
  named_functions[fn]=key
  if executing_module then module_function(key,code,fn,executing_module.source) end
  return {key=key,code=code}
end
function M.namespace_function(key,target)
  if target then
    local actual=named_functions[target] or functions[target] and functions[target].code
    if actual and actual.module==key.module and actual.selector==key.selector and
      (key.module=="" or executing_module and executing_module.name==key.module) then return target end
  end
  return module_function(key)
end

local function module_key(name)
  assert(type(name)=='string' or type(name)=='number','module exports require string or numeric table keys')
  return type(name)=='string' and {String=name} or {Number=tostring(name)}
end

local function output_key(key)
  if key.String~=nil then return key.String end
  return assert(tonumber(key.Number),'invalid Lua table key')
end

local function logical_output(value)
  local declarations=require("typeql.runtime.declarations")
  local receiver=D.qualified_receiver(value) or value
  if not (S.is(receiver) or D.is_expr(receiver) or E.is_metric(receiver)) then return nil end
  local ns=D.qualified_namespace(value)
  local view=ns and NS.state(ns)
  return {input=declarations.reference(receiver),shape=S.is(receiver) and "Dimension" or "Metric",
    view=view and {namespace=view.namespace or view.name,views=view.views or J.array()}}
end

local function fact_output(value)
  local fact=D.fact_state(value)
  return {dtype=require("typeql.runtime.declarations").reference(fact.type,"type"),
    literal=fact.value==nil and J.null or N.scalar(fact.value),unit=rawequal(value,D.unit),annotated=fact.annotated}
end

local function restore_logical(value)
  local reference=require("typeql.runtime.declarations").returned_object(value.shape,value.input)
  if clean(value.view) then reference=reference.with_namespace(NS.restore_view(value.view)) end
  return reference
end

local function restore_fact(value)
  local dtype=require("typeql.runtime.declarations").returned_dimension(value.dtype)
  return D.recorded_fact(dtype,clean(value.literal),value.unit,value.annotated)
end

function M.module_output(value,name,source)
  local declarations=require('typeql.runtime.declarations')
  local callables=J.object()
  local bound,seen,tables={},{},{}
  local function encode(value,path)
    local kind=type(value)
    if kind=='boolean' or kind=='number' or kind=='string' then
      assert(kind~='number' or value==value and value~=math.huge and value~=-math.huge,'uncacheable Lua number')
      return {kind='Scalar',value=value}
    end
    local symbolic=logical_output(value)
    if symbolic then return {kind="Symbolic",value=symbolic} end
    if D.is_value(value) then return {kind="Fact",value=fact_output(value)} end
    local namespace=NS.state(value)
    if namespace and not namespace.source then
      return {kind='Namespace',value={namespace=namespace.namespace or namespace.name,views=namespace.views or J.array()}}
    end
    if require('typeql.source').state(value) then
      return {kind='Physical',value=declarations.reference(value)}
    end
    if kind=='function' then
      local old=functions[value]
      local key=old and old.code or named_functions[value] or bound[value]
      if not key then
        key={module=name,selector=J.encode(path)}
        callables[key.selector]=callable_record(value,key.selector)
        bound[value]=key
      end
      return {kind='Callable',value=key}
    end
    assert(require('typeql.util').is_plain(value),'uncacheable Lua module result')
    if seen[value] then return {kind='Alias',value=seen[value]} end
    local id=#tables+1;tables[id]=value;seen[value]=id
    local entries=J.array()
    for _,name in ipairs(sorted(value)) do
      local key=module_key(name)
      path[#path+1]=key
      entries[#entries+1]=J.array{key,encode(value[name],path)}
      path[#path]=nil
    end
    return {kind='Container',value={id=id,entries=entries}}
  end
  local output=encode(value,J.array())
  return output,callables,function(saved)
    for fn,key in pairs(bound) do module_function(key,callables[key.selector],fn,source) end
    return M.module_result(saved,tables)
  end
end

function M.module_result(output,tables)
  tables=tables or {}
  local function decode(spec)
    local kind,value=spec.kind,spec.value
    if kind=='Scalar' then return value end
    if kind=='Callable' then return module_function(value) end
    if kind=='Namespace' then return NS.restore_view(value) end
    if kind=='Physical' then return require('typeql.source').new(P.implicit(),value) end
    if kind=="Fact" then return restore_fact(value) end
    if kind=="Symbolic" then return restore_logical(value) end
    if kind=='Alias' then return assert(tables[value],'missing Lua module table alias') end
    assert(kind=='Container','unknown Lua module result '..tostring(kind))
    local t=tables[value.id] or {};tables[value.id]=t
    for _,entry in ipairs(value.entries) do t[output_key(entry[1])]=decode(entry[2]) end
    return t
  end
  return decode(output)
end
local function call_outputs(values)
  local seen,next_id={},0
  local function output(value)
    local kind=type(value)
    if value==nil or value==J.null or kind=='boolean' or kind=='number' or kind=='string' then
      return {kind='Literal',value=value==nil and J.null or value}
    end
    local symbolic=logical_output(value)
    if symbolic then return {kind="Symbolic",value=symbolic} end
    if D.is_value(value) then return {kind="Fact",value=fact_output(value)} end
    local ns=NS.state(value)
    if ns and not ns.source then return {kind='Namespace',value={namespace=ns.name or ns.namespace,views=ns.views or J.array()}} end
    assert(require('typeql.util').is_plain(value),'uncacheable Lua return value')
    if seen[value] then return {kind='Alias',value=seen[value]} end
    next_id=next_id+1
    local id=next_id
    seen[value]=id
    local entries=J.array()
    for _,name in ipairs(sorted(value)) do
      assert(type(name)=='string' or type(name)=='number','uncacheable table key in Lua return')
      local key=type(name)=='string' and {String=name} or {Number=tostring(name)}
      entries[#entries+1]=J.array{key,output(value[name])}
    end
    return {kind='Container',value={id=id,entries=entries}}
  end
  local results=J.array()
  for i=1,values.n do results[i]=output(values[i]) end
  return results
end
function M.invoke(fn,...)
  local spec=assert(functions[fn],'missing exported callable definition')
  if not spec.module_callable then return fn(...) end
  local args=table.pack(...)
  local arguments=J.array()
  local active={}
  local function argument(value)
    local namespace=NS.state(value)
    if namespace and not namespace.source then
      return {kind='Namespace',value={namespace=namespace.namespace or namespace.name,views=namespace.views or J.array()}}
    end
    local symbolic=logical_output(value)
    if symbolic then return {kind="Object",value={input=symbolic.input,view=symbolic.view}} end
    if value~=J.null and type(value)=="table" then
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
    local memo=N.request{operation='storage',method='exported_call_start',code=assert(spec.code),arguments=arguments,
      reason=not serializable and 'closure or unsupported argument' or nil}
    if memo.hit then
      local values,references,containers={},{},{}
      M.constructor_memo_hits=(M.constructor_memo_hits or 0)+1
      local function output(spec)
        local kind,value=spec.kind,spec.value
        if kind=='Literal' then return clean(value) end
        if kind=="Argument" then
          local argument=args
          for _,key in ipairs(value) do argument=argument[key] end
          return argument
        end
        if kind=="Symbolic" then
          local key=J.encode(value)
          if not references[key] then references[key]=restore_logical(value) end
          return references[key]
        end
        if kind=="Namespace" then return NS.restore_view(value) end
        if kind=="Fact" then return restore_fact(value) end
        if kind=='Alias' then return assert(containers[J.encode(value)],'missing memo container alias') end
        assert(kind=='Container','unknown typed memo output '..tostring(kind))
        local result={};containers[J.encode(value.path)]=result
        for _,entry in ipairs(value.entries) do
          result[output_key(entry[1])]=output(entry[2])
        end
        return result
      end
      for i,spec in ipairs(memo.outputs) do values[i]=output(spec) end
      return table.unpack(values,1,#memo.outputs)
    end
    local outcome=table.pack(xpcall(function()
      local target=spec.bound
      if not target then
        module_loader(name,true)
        spec=assert(functions[fn],'module callable is unavailable')
        target=assert(spec.bound,'module implementation is unavailable')
      end
      if spec.compiled_source then
        D.scope.set_source(spec.path,spec.compiled_source)
        N.request{operation='storage',method='runtime_source',path=spec.path,source=spec.compiled_source}
      end
      local values=table.pack(execute_code(function(...)
        M.executed_constructors=(M.executed_constructors or 0)+1
        return D.scope.with_origin(spec.path,spec.line,target,...)
      end,table.unpack(args,1,args.n)))
      if memo.key then
        local cacheable,results=pcall(call_outputs,values)
        if cacheable then
          N.request{operation='storage',method='exported_call_finish',key=memo.key,results=results}
        else
          N.request{operation='storage',method='exported_call_cancel',key=memo.key}
        end
      end
      return table.unpack(values,1,values.n)
    end,function(failure) return failure end))
    if not outcome[1] then
      if memo.key then pcall(N.request,{operation='storage',method='exported_call_cancel',key=memo.key}) end
      error(outcome[2],0)
    end
    return table.unpack(outcome,2,outcome.n)
  end
  error('unreachable Lua callable state')
end
function M.call(fn,...) if functions[fn] then return M.invoke(fn,...) end;return fn(...) end
return M
