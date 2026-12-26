-- Saved module exports and ordinary Lua callable metadata.
local N=require('typeql.native')
local J=require('typeql.json')
local D=require('typeql.dimensions.core')
local S=D.sets
local NS=require('typeql.namespaces')
local M={}
local functions=setmetatable({}, {__mode='k'})
local module_wrappers={}
local targets={}
-- Explicit worker diagnostics only. A normal rebuild never scans live closures.
function M.reference_stats()
  collectgarbage('collect')
  local stats=require('typeql.runtime.declarations').reference_counts()
  stats.heap_kib=collectgarbage('count')
  stats.modules=0
  for _ in pairs(targets) do stats.modules=stats.modules+1 end
  return stats
end
local staged={}
local named_functions=setmetatable({}, {__mode="k"})
local executing_module
local active_calls={}
local loaded_sources={}
function M.executing_module() return executing_module and executing_module.name end
-- Both tostring and %s run in the current invocation. A memo hit skips that
-- invocation entirely, so its labels must never advance the caller's counter.
function M.display_ordinal(value,fallback)
  local owner=active_calls[#active_calls] or executing_module or fallback
  local labels=owner.labels
  if not labels then labels=setmetatable({count=0},{__mode='k'});owner.labels=labels end
  local number=labels[value]
  if not number then labels.count=labels.count+1;number=labels.count;labels[value]=number end
  return number
end
-- A memo hit restores the call's own declarations and view checks.
-- Unmemoized calls share their caller's scope.
local function declaration_owner()
  for i=#active_calls,1,-1 do
    if active_calls[i].memoized then return active_calls[i] end
  end
  return executing_module
end
function M.declared_namespaces()
  local owner=declaration_owner()
  if owner then
    owner.namespaces=owner.namespaces or {}
    return owner.namespaces
  end
end
function M.next_view_ordinal()
  local owner=declaration_owner() or M
  owner.view_ordinal=(owner.view_ordinal or 0)+1
  return owner.view_ordinal
end

local uncacheable={}
local function unsupported(message) error({[uncacheable]=message},0) end
local function encode_optional(encode,...)
  local result=table.pack(pcall(encode,...))
  if result[1] then return table.unpack(result,2,result.n) end
  local failure=result[2]
  if type(failure)=='table' and failure[uncacheable] then return nil,failure[uncacheable] end
  error(failure,0)
end
function M.begin_request()
  M.view_ordinal=0
  module_wrappers={};loaded_sources={};staged={};M.deferred=nil;M.forbidden=nil
  -- Per-request counts: the worker sums them over a rebuild wave.
  M.executed_constructors=0;M.constructor_memo_hits=0
  NS.begin_request()
  if require('typeql.runtime.declarations').begin_request() then targets={} end
  D.scope.begin_request()
end
-- Weak facade metadata belongs to its live object (including CLI transport
-- handles); command environments and registries must not retain those objects.
function M.end_request()
  module_wrappers={};loaded_sources={};staged={}
  D.scope.end_request()
end
local function execute_code(fn,...)
  local result=table.pack(N.execute_code(pcall,fn,...))
  if not result[1] then error(result[2],0) end
  return table.unpack(result,2,result.n)
end
M.execute_code=execute_code
local instantiate=require("typeql.lsp.callable_environment").instantiate
function M.execute_module(chunk,name,path,source,on_error)
  local previous=executing_module
  executing_module={name=name,reported={}};loaded_sources[path]=source
  local function run()
    return N.execute_code(xpcall,chunk,N.capture_failure)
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
  if not rawequal(value,J.null) then return value end
end
-- Refuse lossy transport while encode_optional can still bypass the memo.
local function check_scalar(value)
  if type(value)=='number' and (value~=value or math.abs(value)==math.huge) then
    unsupported('uncacheable Lua number')
  elseif type(value)=='string' and not require('typeql.runtime.declarations').text(value) then
    unsupported('uncacheable Lua string')
  end
end
local function sorted(values)
  local keys={}
  for key in pairs(values) do
    if type(key)~='string' and type(key)~='number' then unsupported('unsupported Lua table key') end
    check_scalar(key)
    if type(key)=='number' and tonumber(tostring(key))~=key then unsupported('lossy Lua table key') end
    keys[#keys+1]=key
  end
  table.sort(keys,function(a,b) return tostring(a)<tostring(b) end);return keys
end
local function callable_record(value)
  local info=debug.getinfo(value,'Su')
  local path=N.callable_file(value)
  if not path then return nil end
  local line,last=math.max(1,info.linedefined),math.max(1,info.lastlinedefined)
  local source=loaded_sources[path]
  local spec=source and N.saved_callable(source,line,last)
  if not spec then
    -- Loose scripts can export a function whose source is not in the saved
    -- module loader. Read its compiled parameter names, never live local values.
    local parameters=J.array()
    for i=1,info.nparams do parameters[i]=debug.getlocal(value,i) end
    spec={parameters=parameters,vararg=info.isvararg,fallbacks=J.object()}
  end
  spec.path=path;spec.line=line;spec.last=last
  functions[value]=spec
  return spec
end
function M.callable_key(value) return named_functions[value] or functions[value] and functions[value].code end
local function module_function(key,code,target,source,address)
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
    spec.bound=target;spec.compiled_source=source
    spec.address=address
    functions[wrapper]=spec
  end
  return wrapper
end

function M.declare_namespace_function(namespace,name,fn)
  local known=named_functions[fn] or functions[fn] and functions[fn].code
  if known then return {key=known} end
  local key={module=executing_module and executing_module.name or "",selector="namespace:"..J.encode(J.array{namespace,name})}
  local code=callable_record(fn)
  if not code then return nil end
  named_functions[fn]=key
  if executing_module then
    staged[key.selector]={fn=fn,source=loaded_sources[code.path]}
  end
  return {key=key,code=code}
end
function M.prepare_captures()
  return require('typeql.runtime.declarations').prepare_captures(staged)
end
function M.finish_module(name,success)
  targets[name]=success and next(staged) and staged or nil
  staged={}
end
function M.namespace_reference(saved,dispatch)
  local fn=function(...) return dispatch(nil,...) end
  named_functions[fn]=saved.key
  return fn
end
local function wait_for(namespace,name,location,restore)
  if executing_module and not M.deferred then
    local chain=J.array()
    for _,frame in ipairs(active_calls) do
      if frame.location then chain[#chain+1]=frame.location end
    end
    -- A restored module needs the closures of other modules in turn. Those
    -- this process still holds are not executed again.
    local loaded
    if restore then
      loaded=J.array()
      for module in pairs(targets) do loaded[#loaded+1]=module end
      table.sort(loaded)
    end
    M.deferred={namespace=namespace,name=name,location=location,restore=restore,loaded=loaded,chain=chain}
  end
end
function M.call_namespace(namespace,name,saved,lookup_site,...)
  local key=saved and saved.key
  N.request{operation='storage',method='namespace_call',namespace=namespace,name=name,key=key}
  local where=D.scope.location()
  if where.path=='<runtime>' then where=lookup_site end
  if not saved then
    wait_for(namespace,name,where)
    local message=where.path..':'..where.line..': no exported Lua function '..namespace..'.'..name
    error(message,0)
  end
  return module_function(key,saved.code,nil,nil,{namespace=namespace,name=name,location=where})(...)
end

local function module_key(name)
  return type(name)=='string' and {String=name} or {Number=tostring(name)}
end

local function output_key(key)
  if key.String~=nil then return key.String end
  return assert(tonumber(key.Number),'invalid Lua table key')
end

local function memo_reference(value,slot,argument)
  local declarations=require("typeql.runtime.declarations")
  local ref=declarations.reference(value,slot,argument)
  if declarations.awaiting_publication(ref) then
    unsupported('the caller supplies the nominal declaration key')
  end
  return ref
end

local function logical_output(value,mode,returned_reads)
  local declarations=require("typeql.runtime.declarations")
  local receiver=D.qualified_receiver(value) or value
  if not (D.is(receiver)) then return nil end
  local ns=D.qualified_namespace(value)
  local view=ns and NS.state(ns)
  local read=returned_reads and declarations.returned_read_site(receiver)
  local input=mode=='module' and declarations.output_reference(receiver) or memo_reference(receiver,nil,mode=='argument')
  if read then returned_reads[#returned_reads+1]={receiver,read} end
  return {input=input,shape=S.is(receiver) and "Dimension" or "Metric",
    construction=read or mode~='argument' and S.is(receiver) and S.state(receiver).definition or nil,
    view=view and {namespace=view.namespace or view.name,views=view.views or J.array()}}
end

local function fact_output(value,mode)
  local fact=D.fact_state(value)
  check_scalar(fact.value)
  local reference=mode=='module' and require("typeql.runtime.declarations").reference or memo_reference
  return {dtype=reference(fact.type,"type"),
    literal=fact.value==nil and J.null or N.scalar(fact.value),unit=rawequal(value,D.unit),annotated=fact.annotated==true}
end

local function restore_logical(value)
  local declarations=require("typeql.runtime.declarations")
  local reference=declarations.returned_object(value.shape,value.input)
  if value.shape=='Metric' and clean(value.construction) then
    declarations.defer_returned_read(reference,value.construction)
  end
  if clean(value.view) then reference=reference:with_namespace(NS.restore_view(value.view)) end
  return reference
end

local function restore_fact(value)
  local dtype=require("typeql.runtime.declarations").returned_dimension(value.dtype)
  return D.recorded_fact(dtype,clean(value.literal),value.unit,value.annotated)
end

-- from_lua allows 128 levels. Reserve 32 for call metadata and symbolic leaves.
-- Each container adds four levels (value, entries, pair, child).
local memo_depth=(128-32)//4
local function encoder(mode,context,returned_reads)
  local module=mode=='module'
  local argument=mode=='argument'
  local seen={}
  local function encode(input,path)
    local kind=type(input)
    if kind=='boolean' or kind=='number' or kind=='string' or
        not module and (input==nil or rawequal(input,J.null)) then
      check_scalar(input)
      return {kind='Literal',value=input==nil and J.null or input}
    end
    if mode=='output' then
      if context[input] then return {kind='Argument',value=J.array{context[input]}} end
      if seen[input] then return {kind='Alias',value=seen[input]} end
      seen[input]=path
    end
    local symbolic=logical_output(input,mode,returned_reads)
    if symbolic then return {kind='Symbolic',value=symbolic} end
    local ns=NS.state(input)
    if ns and not ns.source then
      return {kind='Namespace',value={namespace=ns.namespace or ns.name,views=ns.views or J.array()}}
    end
    if argument then
      -- Mutable inputs can escape or be changed. Even walking their shape can
      -- run metamethods or expand a shared table exponentially.
      unsupported('runtime arguments need a fresh callable invocation')
    end
    if D.is_value(input) then return {kind='Fact',value=fact_output(input,mode)} end
    if module then
      if kind=='function' then
        local old=functions[input]
        local key=old and old.code or named_functions[input] or context.bound[input]
        if not key then
          key={module=context.name,selector=J.encode(path)}
          local code=callable_record(input)
          if not code then unsupported('native functions cannot be cached') end
          context.callables[key.selector]=code
          context.bound[input]=key
        end
        return {kind='Callable',value=key}
      end
    end
    if not require('typeql.util').is_plain(input) then unsupported(module and 'uncacheable Lua module result' or 'uncacheable Lua return value') end
    if module then
      if seen[input] then return {kind='Alias',value=seen[input]} end
      seen[input]=path
      context.tables[J.encode(path)]=input
    end
    if mode=='output' and #path>memo_depth then unsupported('uncacheable Lua table depth') end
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
  local function decode(spec,parent,slot)
    local kind,value=spec.kind,spec.value
    if kind=='Literal' then return clean(value) end
    if kind=='Callable' then return module_function(value) end
    if kind=='Namespace' then return NS.restore_view(value) end
    if kind=='Fact' then return restore_fact(value) end
    if kind=='Argument' then return args[value[1]] end
    if kind=='Symbolic' then return restore_logical(value) end
    if kind=='Alias' then
      if not args then return assert(tables[J.encode(value)],'missing Lua module alias') end
      local target=tables[value[1].Return+1]
      for i=2,#value do target=rawget(target,output_key(value[i])) end
      return assert(target,'missing Lua return alias')
    end
    assert(kind=='Container','unknown Lua result '..tostring(kind))
    local result
    if args then
      -- Make the container visible to its own children before decoding them.
      result={}
      parent[slot]=result
    else
      local key=J.encode(value.path)
      result=tables[key] or {};tables[key]=result
    end
    for _,entry in ipairs(value.entries) do
      local key=output_key(entry[1])
      result[key]=decode(entry[2],result,key)
    end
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

local function call_outputs(values,slots,returned_reads)
  local encode=encoder('output',slots,returned_reads)
  local results=J.array()
  for i=1,values.n do results[i]=encode(values[i],J.array{{Return=i-1}}) end
  return results
end

function M.invoke(fn,...)
  local spec=assert(functions[fn],'missing exported callable definition')
  if not spec.module_callable then return fn(...) end
  for _,frame in ipairs(active_calls) do
    local key=frame.key
    if key.module==spec.code.module and key.selector==spec.code.selector then
      local where=D.scope.location()
      error(where.path..':'..where.line..': cyclic exported Lua call',0)
    end
  end
  local args=table.pack(...)
  local declarations=require('typeql.runtime.declarations')
  local slots,uses={},{}
  local arguments,reason=encode_optional(function()
    local arguments=J.array()
    local receivers={}
    local argument=encoder('argument')
    for i=1,args.n do
      local input=args[i]
      local encoded=argument(input)
      if encoded.kind=='Symbolic' or encoded.kind=='Namespace' then
        -- Two distinct wrappers may denote the same cell. The key cannot
        -- distinguish that call from one passing the same wrapper twice.
        if slots[input] then unsupported('repeated Lua argument identity') end
        slots[input]=i
        if encoded.kind=='Symbolic' and encoded.value.shape=='Metric' then
          -- Different views can share one deferred read. The call key
          -- cannot tell that alias from two independent source reads.
          local receiver=D.qualified_receiver(input) or input
          if receivers[receiver] then unsupported('repeated Lua argument identity') end
          receivers[receiver]=true
          uses[i]=declarations.metric_uses(input)
        end
      end
      arguments[i]=encoded
    end
    return arguments
  end)
  local name=assert(clean(spec.module_name),'missing callable module')
  local memo=N.request{operation='storage',method='exported_call_start',code=assert(spec.code),arguments=arguments or J.array(),
    reason=reason}
  if memo.hit then
    for _,i in ipairs(memo.consumed) do declarations.reference(args[i]) end
    local values={}
    M.constructor_memo_hits=(M.constructor_memo_hits or 0)+1
    local output=decoder(values,args)
    for i,spec in ipairs(memo.outputs) do values[i]=output(spec,values,i) end
    return table.unpack(values,1,#memo.outputs)
  end
  active_calls[#active_calls+1]={key=spec.code,location=spec.address and spec.address.location,
    memoized=memo.key~=nil}
  local outcome=table.pack(xpcall(function()
    local entry=targets[name] and targets[name][spec.code.selector]
    local target=spec.bound or entry and entry.fn
    if not target then
      local address=spec.address
      if address then wait_for(address.namespace,address.name,address.location,name) end
      error('exported Lua implementation is unavailable',0)
    end
    local source=spec.compiled_source or entry and entry.source
    -- A provider can create a closure that the caller publishes later.
    -- Keep its original text for callable_record and future diagnostics.
    if source then loaded_sources[spec.path]=source end
    -- Rust maps positions against the last compiled text for each path.
    -- Scope the observation to one execution, including nested calls.
    local reported=executing_module and executing_module.reported
    if source and (not reported or reported[spec.path]~=source) then
      N.request{operation='storage',method='runtime_source',path=spec.path,source=source}
      if reported then reported[spec.path]=source end
    end
    target=instantiate(target)
    local checkpoint=memo.key and declarations.memo_checkpoint(slots)
    local values=table.pack(execute_code(function(...)
      M.executed_constructors=(M.executed_constructors or 0)+1
      return D.scope.with_origin(spec.path,spec.line,target,...)
    end,table.unpack(args,1,args.n)))
    if memo.key then
      local returned_reads={}
      local results=encode_optional(call_outputs,values,slots,returned_reads)
      if results and declarations.finish_memo(checkpoint) then
        local consumed=J.array()
        for i=1,args.n do
          if uses[i] and declarations.metric_uses(args[i])~=uses[i] then
            consumed[#consumed+1]=i
          end
        end
        N.request{operation='storage',method='exported_call_finish',key=memo.key,results=results,consumed=consumed}
      else
        N.request{operation='storage',method='exported_call_cancel',key=memo.key}
      end
      for _,read in ipairs(returned_reads) do
        declarations.defer_returned_read(read[1],read[2])
      end
    end
    return table.unpack(values,1,values.n)
  end,function(failure) return failure end))
  active_calls[#active_calls]=nil
  if not outcome[1] then
    if memo.key then
      pcall(N.request,{operation='storage',method='exported_call_cancel',key=memo.key})
    end
    error(outcome[2],0)
  end
  return table.unpack(outcome,2,outcome.n)
end
return M
