-- Transport only. Rust receives ordinary, versioned data, never Lua closures.
assert(_VERSION == 'Lua 5.4', 'TypeQL requires Lua 5.4')
local json = require('typeql.json')
local paths = require('typeql.paths')
local native=require('typeql._host')
assert(native.abi==25, 'incompatible TypeQL SDK ABI; rebuild the SDK')
local M={library=paths.normalize(assert(package.searchpath('typeql.native',package.path)))}
-- A coroutine stack ends at its body. Rust records the resuming call site so a
-- diagnostic raised inside the coroutine reports the line that resumed it.
local resume,create,status,close,protected=coroutine.resume,coroutine.create,coroutine.status,coroutine.close,pcall
local function resumed(co,...)
  native.resume_site()
  local values=table.pack(protected(resume,co,...))
  native.resume_done()
  if not values[1] then error(values[2],0) end
  return table.unpack(values,2,values.n)
end
coroutine.resume=resumed
-- A wrapped thread has the same lifetime as a directly captured coroutine.
-- Do not retain the wrapper or inspect SDK upvalues when copying a closure.
local wrapped_coroutines=setmetatable({},{__mode='k'})
function M.wrapped_coroutine(fn) return wrapped_coroutines[fn] end
function coroutine.wrap(body)
  local co=create(body)
  local function step(...)
    local values=table.pack(resumed(co,...))
    if values[1] then return table.unpack(values,2,values.n) end
    if status(co)=='dead' then close(co) end
    if type(values[2])=='string' then error(values[2],2) end
    error(values[2],0)
  end
  wrapped_coroutines[step]=true
  return step
end
local error_mt={__tostring=function(self) return tostring(self.message) end}
local function failure(message,code)
  if not code then return message end
  return setmetatable({message=message,cause=message,code=code},error_mt)
end
-- Text of an arbitrary error value; a table address would make it nondeterministic.
local function error_text(value)
  local kind=type(value)
  if kind=='string' or kind=='number' then return tostring(value) end
  local metatable=getmetatable(value)
  if type(metatable)=='table' and rawget(metatable,'__tostring') then return tostring(value) end
  if kind=='userdata' then return tostring(value) end
  return '(error object is a '..kind..' value)'
end
-- Runs at the failing frame: a message without a source position (error({}),
-- error(nil), level 0) is located at the innermost model frame.
function M.capture_failure(value)
  if getmetatable(value)==error_mt then return value end
  local message=error_text(value)
  if not message:match('^[^\n]-%.lua:%d+: ') then
    local scope=package.loaded['typeql.dimensions.scope']
    local where=scope and scope.location()
    if where and where.path~='<runtime>' then message=where.path..':'..where.line..': '..message end
  end
  return setmetatable({cause=message,message=debug.traceback(message,2),original=value},error_mt)
end
function M.error_cause(value) return getmetatable(value)==error_mt and value.cause or tostring(value) end
function M.error_value(value)
  if getmetatable(value)==error_mt and not value.code then return value.original end
  return value
end
M.execute_code=native.execute_code
-- Valid UTF-8 of bounded size: user error values may be arbitrary bytes.
M.diagnostic_text=native.diagnostic_text
-- Each module execution has its own Lua instruction budget (semantics §3.3).
M.budget_enter=native.budget_enter
M.max_formula_depth=native.max_formula_depth
M.budget_leave=native.budget_leave
M.project_chunk=native.project_chunk
M.clone_callable=native.clone_callable
M.capture_callable=native.capture_callable
M.method_construction=native.method_construction
M.node_reference=native.node_reference;M.reference_generation=native.reference_generation
M.file_use=native.file_use
M.file_default=native.file_default
M.file_context=native.file_context
M.file_access=native.file_access
M.file_location=native.file_location
M.namespace_options=native.namespace_options
M.namespace_name=native.namespace_name
M.witness_form=native.witness_form
M.callable_file=native.callable_file
M.saved_callable=native.saved_callable
M.construction_scope=native.construction_scope
function M.emit(request)
  local success,message,code=native.emit(request)
  if not success then error(failure(message,code),2) end
end
function M.error_code(value) return getmetatable(value)==error_mt and value.code or nil end
function M.observe(path,loaded_source)
  path=paths.normalize(path)
  M.request{operation='storage',method='file',path=path,loaded_source=loaded_source}
end
function M.scalar(value)
  if type(value)=='number' and (value~=value or math.abs(value)==math.huge) then return {nonfinite=true} end
  return value
end
local function receive(request)
  local response,message,code=native.request(request)
  if response==nil then error(failure(message,code),2) end
  return response
end
-- Looking at a namespace member does not cross a semantic barrier. A file's
-- own Lua functions are already tracked by its namespace facade.
function M.namespace_callable(namespace,name)
  return receive{operation='storage',method='read_namespace_callable',namespace=namespace,name=name}
end
function M.request(request)
  local declarations=package.loaded['typeql.runtime.declarations']
  if declarations then declarations.flush() end
  return receive(request)
end
local observing=false
function M.command(fn,...)
  local args=table.pack(...)
  local was_observing=observing
  local function body(callables)
    observing=true
    require('typeql.namespaces').saved_callables(callables)
    for name in pairs(package.loaded) do
      local path=package.searchpath(name,package.path)
      if path then M.observe(path) end
    end
    local values=table.pack(xpcall(fn,M.capture_failure,table.unpack(args,1,args.n)))
    if not values[1] then error(values[2],0) end
    local declarations=package.loaded['typeql.runtime.declarations']
    if declarations then declarations.finish_reads();declarations.finish_nominals();declarations.flush() end
    return table.unpack(values,2,values.n)
  end
  local result=table.pack(native.command(body))
  observing=was_observing
  local namespaces=package.loaded['typeql.namespaces']
  if namespaces then namespaces.saved_callables({}) end
  if not result[1] then error(failure(result[2],result[3]),0) end
  return table.unpack(result,2,result.n)
end
local lua_searcher=package.searchers[2]
package.searchers[2]=function(name)
  local path=package.searchpath(name,package.path)
  if path and observing then M.observe(path) end
  local loader,path=lua_searcher(name)
  if type(loader)~='function' then return loader,path end
  return function(...)
    local declarations=package.loaded['typeql.runtime.declarations']
    local previous=type(declarations)=='table' and declarations.begin_reads()
    local values=table.pack(pcall(loader,...))
    if type(declarations)=='table' then
      if values[1] then declarations.finish_reads(previous);declarations.flush()
      else declarations.cancel_reads(previous) end
    end
    if not values[1] then error(values[2],0) end
    return table.unpack(values,2,values.n)
  end,path
end
-- Construction references can precede the namespace assignment that supplies
-- their address. Hold only the notifications that depend on those references.
function M.nominal_references(send,address_fields)
  address_fields=address_fields or {}
  local current={roots={}}
  local pending,waiting={},{}
  local function waiting_for(ref)
    return type(ref)=='string' and waiting[ref:gsub(':type$',''):gsub(':receiver$','')]
  end
  local function ready(record)
    -- Waiting changes between attempts. Within one attempt visit shared
    -- syntax once, including all children that mark roots as referenced.
    local seen={}
    local function known(value)
      if seen[value]~=nil then return seen[value] end
      local complete=true
      local addresses=address_fields[value]
      for key,child in next,value do
        if addresses and addresses[key] then
          local dependency=waiting_for(child)
          if dependency then
            if type(dependency)=="table" then dependency.referenced=true end
            complete=false
          end
        elseif type(child)=='table' and not known(child) then
          complete=false
        end
      end
      seen[value]=complete
      return complete
    end
    return known(record)
  end
  local function send_ready(record)
    if record.ref then waiting[record.ref]=nil end
    send(record)
  end
  local function drain()
    local progressed=true
    while progressed and #pending>0 do
      local remaining={}
      progressed=false
      for _,item in ipairs(pending) do
        if ready(item.record) then send_ready(item.record);progressed=true
        else remaining[#remaining+1]=item end
      end
      pending=remaining
    end
  end
  local channel={}
  function channel.append(record)
    if next(waiting)==nil or ready(record) then
      send_ready(record)
      if #pending>0 then drain() end
    else
      if record.ref then waiting[record.ref]=true end
      pending[#pending+1]={scope=current,record=record}
    end
  end
  function channel.begin_scope()
    current={parent=current,roots={}}
    return current
  end
  function channel.hold(root)
    local roots=current.roots
    roots[#roots+1]=root
    waiting[root.ref]=root
  end
  local function finish_roots(first)
    local roots=current.roots
    for i=first,#roots do
      local root=roots[i]
      if not root.bound then
        if root.referenced then
          channel.append{kind='sdk',name='unpublished_dimension',ref=root.ref,location=root.location}
        else
          waiting[root.ref]=nil
          if root.unpublished then channel.append(root.unpublished()) end
        end
      end
    end
    for i=#roots,first,-1 do roots[i]=nil end
    drain()
  end
  function channel.memo_checkpoint()
    return {first=#current.roots+1,tail=pending[#pending]}
  end
  channel.waiting_for=waiting_for
  function channel.finish_memo(checkpoint)
    -- A declaration waiting for a publication outside this call belongs to
    -- the enclosing scope. Never save a partial list of the call's effects.
    if #pending>0 and pending[#pending]~=checkpoint.tail then return false end
    finish_roots(checkpoint.first)
    return #pending==0 or pending[#pending]==checkpoint.tail
  end
  function channel.finish_scope(scope)
    if scope and scope~=current then return end
    finish_roots(1)
    current=current.parent or {roots={}}
  end
  function channel.cancel_scope(scope)
    if not scope or scope~=current then return end
    for _,root in ipairs(current.roots) do waiting[root.ref]=nil end
    local remaining={}
    for _,item in ipairs(pending) do
      if item.scope~=scope then remaining[#remaining+1]=item
      elseif item.record.ref then waiting[item.record.ref]=nil end
    end
    pending=remaining
    current=current.parent
  end
  return channel
end

return M
