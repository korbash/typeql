-- Saved module exports and ordinary Lua callable metadata.
local N=require('typeql.native')
local J=require('typeql.json')
local D=require('typeql.dimensions.core')
local S=D.sets
local NS=require('typeql.namespaces')
local M={}
local module_loader
function M.set_environment(_,_,_,physical_loader) module_loader=physical_loader end
local functions=setmetatable({}, {__mode='k'})
local module_wrappers={}
local named_functions=setmetatable({}, {__mode="k"})
local executing_module
local loaded_sources={}
function M.executing_module() return executing_module and executing_module.name end
function M.loaded_source(path) return loaded_sources[path] end

local uncacheable={}
local function unsupported(message) error({[uncacheable]=message},0) end
local function encode_optional(encode,...)
  local result=table.pack(pcall(encode,...))
  if result[1] then return table.unpack(result,2,result.n) end
  local failure=result[2]
  if type(failure)=='table' and failure[uncacheable] then return nil,failure[uncacheable] end
  error(failure,0)
end
local function traceback(err)
  if type(err)=='table' then err.message=debug.traceback(tostring(err),2);return err end
  return debug.traceback(tostring(err),2)
end
function M.begin_request()
  module_wrappers={};loaded_sources={}
  NS.begin_request();require('typeql.runtime.declarations').begin_request();D.scope.begin_request()
end
-- Weak facade metadata belongs to its live object (including CLI transport
-- handles); command environments and registries must not retain those objects.
function M.end_request()
  module_wrappers={};loaded_sources={};module_loader=nil
  D.scope.end_request()
end
local function execute_code(fn,...)
  local result=table.pack(xpcall(N.execute_code,traceback,fn,...))
  if not result[1] then error(result[2],0) end
  return table.unpack(result,2,result.n)
end
M.execute_code=execute_code
function M.execute_module(chunk,name,path,source,on_error)
  local previous=executing_module
  executing_module={name=name,source=source};loaded_sources[path]=source
  local function run()
    return N.execute_code(xpcall,chunk,N.capture_failure,name,path)
  end
  local values=table.pack(pcall(run))
  executing_module=previous
  if not values[1] then error(values[2],0) end
  if not values[2] then
    on_error(values[3])
    error(N.error_value(values[3]),0)
  end
  return table.unpack(values,3,values.n)
end
local function clean(value)
  if value~=J.null then return value end
end
local function sorted(values)
  local keys={};for key in pairs(values) do keys[#keys+1]=key end
  table.sort(keys,function(a,b) return tostring(a)<tostring(b) end);return keys
end
local function callable_record(value)
  local info=debug.getinfo(value,'Su')
  -- Parameter names are code metadata. No runtime stack locals or upvalues are read.
  local parameters=J.array();for i=1,info.nparams do parameters[i]=debug.getlocal(value,i) end
  local metadata=require('typeql.function_metadata')
  local fallbacks=J.object();for _,name in ipairs(parameters) do fallbacks[name]=metadata.has_fallback(value,name) end
  local spec={path=assert(info.source:match('^@(.+)$'),'native functions cannot be model exports'),
    line=math.max(1,info.linedefined),last=math.max(1,info.lastlinedefined),parameters=parameters,vararg=info.isvararg,
    fallbacks=fallbacks,documentation=metadata.get(value)}
  functions[value]=spec
  return spec
end
function M.function_info(value) return functions[value] end
function M.callable_key(value) return named_functions[value] or functions[value] and functions[value].code end
function M.load(module,loader)
  return N.model_factory(function() return (loader or require)(module) end)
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
    spec.kind='Function';spec.code=key;spec.module_callable=true;spec.module_name=key.module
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
  local code=callable_record(fn)
  named_functions[fn]=key
  if executing_module then module_function(key,code,fn,executing_module.source) end
  return {key=key,code=code}
end
local function observe_callable(key)
  N.emit{operation='storage',method='namespace_callable_used',key=key}
end
function M.namespace_function(target,saved)
  if not target then
    observe_callable(saved.key)
    local wrappers=module_wrappers[saved.key.module]
    local bound=wrappers and wrappers[saved.key.selector]
    return bound or module_function(saved.key,saved.code)
  end
  local key=assert(M.callable_key(target),'missing namespace callable key')
  if key.module=="" or key.module==M.executing_module() then return target end
  observe_callable(key)
  return module_function(key)
end

local function module_key(name)
  if type(name)~='string' and type(name)~='number' then unsupported('module exports require string or numeric table keys') end
  return type(name)=='string' and {String=name} or {Number=tostring(name)}
end

local function output_key(key)
  if key.String~=nil then return key.String end
  return assert(tonumber(key.Number),'invalid Lua table key')
end

local function logical_output(value,diagnostic)
  local declarations=require("typeql.runtime.declarations")
  local receiver=D.qualified_receiver(value) or value
  if not (D.is(receiver)) then return nil end
  local ns=D.qualified_namespace(value)
  local view=ns and NS.state(ns)
  return {input=declarations.output_reference(receiver),shape=S.is(receiver) and "Dimension" or "Metric",
    local_fields=declarations.is_prepared(receiver) or nil,
    construction=diagnostic and S.is(receiver) and S.state(receiver).definition or nil,
    view=view and {namespace=view.namespace or view.name,views=view.views or J.array()}}
end

local function fact_output(value)
  local fact=D.fact_state(value)
  return {dtype=require("typeql.runtime.declarations").reference(fact.type,"type"),
    literal=fact.value==nil and J.null or N.scalar(fact.value),unit=rawequal(value,D.unit),annotated=fact.annotated==true}
end

local function restore_logical(value)
  local reference=require("typeql.runtime.declarations").returned_object(value.shape,value.input,value.local_fields==true)
  if clean(value.view) then reference=reference:with_namespace(NS.restore_view(value.view)) end
  return reference
end

local function restore_fact(value)
  local dtype=require("typeql.runtime.declarations").returned_dimension(value.dtype)
  return D.recorded_fact(dtype,clean(value.literal),value.unit,value.annotated)
end

local function encoder(mode,context)
  local module=mode=='module'
  local argument=mode=='argument'
  local active,seen={},{}
  local function encode(input,path)
    local kind=type(input)
    if kind=='boolean' or kind=='number' or kind=='string' or
        not module and (input==nil or input==J.null) then
      if module and kind=='number' and (input~=input or math.abs(input)==math.huge) then
        unsupported('uncacheable Lua number')
      end
      return {kind='Literal',value=input==nil and J.null or input}
    end
    local symbolic=logical_output(input,not argument)
    if symbolic then return {kind='Symbolic',value=symbolic} end
    local ns=NS.state(input)
    if ns and not ns.source then
      return {kind='Namespace',value={namespace=ns.namespace or ns.name,views=ns.views or J.array()}}
    end
    local plain=require('typeql.util').is_plain(input)
    if argument then
      local mt=getmetatable(input)
      if kind~='table' or not (plain or type(mt)=='table' and mt.__typeql_json_kind) then
        unsupported('runtime arguments need a fresh callable invocation')
      end
      if active[input] then unsupported('cyclic callable arguments') end
      active[input]=true
      local array=#input>0 or mt and mt.__typeql_json_kind=='array'
      local result=array and J.array() or J.object()
      for key in pairs(input) do
        if array then
          if type(key)~='number' or key%1~=0 or key<1 or key>#input then
            unsupported('mixed table arguments need a fresh invocation')
          end
        elseif type(key)~='string' then
          unsupported('callable option names must be strings')
        end
      end
      if array then
        for i=1,#input do result[i]=encode(input[i]) end
      else
        for key,item in pairs(input) do result[key]=encode(item) end
      end
      active[input]=nil
      return {kind=array and 'List' or 'Map',value=result}
    end
    if D.is_value(input) then return {kind='Fact',value=fact_output(input)} end
    if module then
      if require('typeql.source').state(input) then
        return {kind='Physical',value=require('typeql.runtime.declarations').reference(input)}
      end
      if kind=='function' then
        local old=functions[input]
        local key=old and old.code or named_functions[input] or context.bound[input]
        if not key then
          if debug.getinfo(input,'S').source:sub(1,1)~='@' then unsupported('native functions cannot be cached') end
          key={module=context.name,selector=J.encode(path)}
          context.callables[key.selector]=callable_record(input)
          context.bound[input]=key
        end
        return {kind='Callable',value=key}
      end
    end
    if not plain then unsupported(module and 'uncacheable Lua module result' or 'uncacheable Lua return value') end
    if seen[input] then return {kind='Alias',value=seen[input]} end
    seen[input]=path
    if module then context.tables[J.encode(path)]=input end
    local entries=J.array()
    for _,name in ipairs(sorted(input)) do
      local key=module_key(name)
      local child=J.array{table.unpack(path)}
      child[#child+1]=key
      entries[#entries+1]=J.array{key,encode(input[name],child)}
    end
    return {kind='Container',value={path=path,entries=entries}}
  end
  return encode
end

local function decoder(tables,args)
  tables=tables or {}
  local references={}
  local function decode(spec)
    local kind,value=spec.kind,spec.value
    if kind=='Literal' then return clean(value) end
    if kind=='Callable' then return module_function(value) end
    if kind=='Namespace' then return NS.restore_view(value) end
    if kind=='Physical' then return require('typeql.source').new(value) end
    if kind=='Fact' then return restore_fact(value) end
    if kind=='Argument' then
      local argument=args
      for _,key in ipairs(value) do argument=argument[key] end
      return argument
    end
    if kind=='Symbolic' then
      if not args then return restore_logical(value) end
      local key=J.encode(value)
      if not references[key] then references[key]=restore_logical(value) end
      return references[key]
    end
    if kind=='Alias' then return assert(tables[J.encode(value)],'missing Lua return table alias') end
    assert(kind=='Container','unknown Lua result '..tostring(kind))
    local key=J.encode(value.path)
    local result=tables[key] or {};tables[key]=result
    for _,entry in ipairs(value.entries) do result[output_key(entry[1])]=decode(entry[2]) end
    return result
  end
  return decode
end

function M.module_output(value,name,source)
  local context={name=name,callables=J.object(),bound={},tables={}}
  local output,reason=encode_optional(encoder('module',context),value,J.array())
  if not output then return nil,reason end
  return output,context.callables,function(saved)
    for fn,key in pairs(context.bound) do module_function(key,context.callables[key.selector],fn,source) end
    return M.module_result(saved,context.tables)
  end
end

function M.module_result(output,tables) return decoder(tables)(output) end

local function call_outputs(values)
  local encode=encoder('output')
  local results=J.array()
  for i=1,values.n do results[i]=encode(values[i],J.array{{Return=i-1}}) end
  return results
end

function M.invoke(fn,...)
  local spec=assert(functions[fn],'missing exported callable definition')
  if not spec.module_callable then return fn(...) end
  local args=table.pack(...)
  local arguments=J.array()
  local argument=encoder('argument')
  local _,reason=encode_optional(function()
    for i=1,args.n do arguments[i]=argument(args[i]) end
    return arguments
  end)
  local name=assert(clean(spec.module_name),'missing callable module')
  assert(module_loader,'module loader is unavailable')(name);spec=assert(functions[fn])
  local memo=N.request{operation='storage',method='exported_call_start',code=assert(spec.code),arguments=arguments,
    reason=reason}
  if memo.hit then
    local values={}
    M.constructor_memo_hits=(M.constructor_memo_hits or 0)+1
    local output=decoder(nil,args)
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
      N.request{operation='storage',method='runtime_source',path=spec.path,source=spec.compiled_source}
    end
    local values=table.pack(execute_code(function(...)
      M.executed_constructors=(M.executed_constructors or 0)+1
      return D.scope.with_origin(spec.path,spec.line,target,...)
    end,table.unpack(args,1,args.n)))
    if memo.key then
      local results=encode_optional(call_outputs,values)
      if results then
        N.request{operation='storage',method='exported_call_finish',key=memo.key,results=results}
      else
        N.request{operation='storage',method='exported_call_cancel',key=memo.key}
      end
    end
    return table.unpack(values,1,values.n)
  end,function(failure) return failure end))
  if not outcome[1] then
    if memo.key then
      local cancelled,cancel_failure=pcall(N.request,{operation='storage',method='exported_call_cancel',key=memo.key})
      if not cancelled then
        local failure=outcome[2]
        local message=tostring(failure)..'\nUnable to cancel exported call: '..tostring(cancel_failure)
        if type(failure)=='table' then failure.message=message else failure=message end
        error(failure,0)
      end
    end
    error(outcome[2],0)
  end
  return table.unpack(outcome,2,outcome.n)
end
function M.call(fn,...) if functions[fn] then return M.invoke(fn,...) end;return fn(...) end
return M
