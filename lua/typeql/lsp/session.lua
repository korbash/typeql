-- One command-local require graph over saved modules. Only the SDK is loaded
-- into package.loaded.
local M = {}
local paths = require('typeql.paths')
local sandbox = require('typeql.lsp.sandbox')
function M.new(read_only,trusted)
  local self = { modules = {}, module_events={}, loading = {}, dependencies = {} }
  self.read_only=read_only==true
  self.trusted=trusted==true
  local entrypoint=os.getenv("TYPEQL_PROJECT_MODULE") or "project"
  local requiring={}
  -- A diagnostic about this require call, located at it.
  local function located(message)
    local where=require('typeql.dimensions.scope').location()
    -- A tail call leaves no frame of the requiring file: use its first line.
    if where.path=='<runtime>' and #requiring>0 then
      local path=package.searchpath(requiring[#requiring],package.path)
      if path then where={path=paths.absolute(path),line=1} end
    end
    return where.path..':'..where.line..': '..message
  end
  local function check_cycle(info)
    if info.cycle then
      error(located('cyclic module dependency: '..table.concat(info.cycle,' -> ')),0)
    end
  end
  local function execute_module(name,reload)
    local native=require('typeql.native')
    if reload then self.modules[name]=nil end
    if self.modules[name]~=nil then
      if self.builder then check_cycle(native.request{operation='storage',method='module_require',name=name}) end
      return self.modules[name]
    end
    local path=package.searchpath(name,package.path)
    if path then path=paths.absolute(path) end
    sandbox.allow_module(name,path)
    if name=='typeql' or name:match('^typeql%.') then if path then self.dependencies[path]=true end;return require(name) end
    -- Resolution is an observed input too: creating an earlier candidate must
    -- invalidate this module even when the previously selected file is intact.
    for template in package.path:gmatch('[^;]+') do
      local candidate=paths.absolute((template:gsub('%?',(name:gsub('%.','/')))))
      native.observe(candidate)
      if candidate==path then break end
    end
    if not path then
      if self.trusted then return require(name) end
      -- Creating any candidate file must execute the requiring module again.
      for template in package.path:gmatch('[^;]+') do
        native.request{operation='storage',method='file_bytes',path=paths.absolute((template:gsub('%?',(name:gsub('%.','/')))))}
      end
      self.direct_failure=located("module '"..name.."' not found")
      error(self.direct_failure,0)
    end
    self.dependencies[path]=true
    native.observe(path)
    local info=native.request{operation='storage',method='module_get',name=name,path=path}
    check_cycle(info)
    -- The recorded failure of a module that did not execute again is that
    -- module's own cause; the requiring module fails with it unchanged.
    if info.error then self.recorded_failure=info.error;error(info.error,0) end
    local definitions=require('typeql.runtime.definitions')
    if not reload and info.output then
      local value=definitions.module_result(info.output)
      self.modules[name]=value
      return value
    end
    self.loading[name]=true
    local executing=false
    local recorded=false
    local declarations=require("typeql.runtime.declarations")
    local previous_reads=declarations.begin_reads()
    local nominal_scope=declarations.begin_nominals()
    local execution_failure
    local budget=native.budget_enter()
    local ok,result=xpcall(function()
      local chunk,source=native.project_chunk(path,self.environment())
      if not chunk then error(path..':1: '..source,0) end
      native.observe(path,source)
      if self.builder then native.emit{operation='transport',method='module_executing',name=name,path=path};executing=true end
      require('typeql.namespaces').begin_file(path)
      local value=definitions.execute_module(chunk,name,path,source,function(err) execution_failure=err end)
      declarations.finish_reads(previous_reads)
      if value==nil then value=true end
      local output,callables,bind
      if not self.read_only then output,callables,bind=definitions.module_output(value,name,source) end
      declarations.finish_nominals(nominal_scope)
      declarations.flush()
      if output then
        local saved=native.request{operation='storage',method='module_save',name=name,path=path,output=output,callables=callables,
          conservative=info.policy.conservative}
        value=bind(saved);recorded=true
      end
      return value
    end,native.capture_failure)
    local exhausted=native.budget_leave(budget)
    if exhausted then ok=false;result=native.capture_failure(exhausted);execution_failure=nil end
    if not ok then declarations.cancel_nominals(nominal_scope);declarations.discard_pending();declarations.cancel_reads(previous_reads) end
    -- A module that fails for any reason, including an unreadable source or a
    -- failed declaration emit, replaces its previous declarations.
    if self.builder and not ok and not executing then
      native.emit{operation='transport',method='module_executing',name=name,path=path};executing=true
    end
    if executing then
      local failure
      if not ok then
        local failure_value=execution_failure or result
        local code=native.error_code(failure_value)
        if not code or code=='invalid-request' then failure={path=path,message=native.diagnostic_text(native.error_cause(failure_value))} end
      end
      native.emit{operation='transport',method='module_finished',name=name,path=path,success=ok,failure=failure,
        conservative=recorded and info.policy.conservative or (ok and {'unsupported module result'} or nil)}
    end
    self.loading[name]=nil
    if not ok then
      if executing or not self.builder then self.module_events[#self.module_events+1]={name=name,path=path,executed=false,failed=true} end
      local failure_value=execution_failure or result
      -- Located text, never a Lua address, reaches the requiring module.
      local code=native.error_code(failure_value)
      if code and code~='invalid-request' then error(native.error_value(result),0) end
      -- A model error is this module's failure, reported where it is: the
      -- requiring module receives it located and does not repeat it.
      local cause=native.error_cause(failure_value)
      if not cause:match('^[^\n]-%.lua:%d+: ') then cause=path..':1: '..cause end
      error(cause,0)
    end
    if result==nil then result=true end
    self.module_events[#self.module_events+1]={name=name,path=path,executed=true,conservative=info.policy and info.policy.conservative or {}}
    if not recorded and not self.read_only then
      self.module_events[#self.module_events].conservative={'unsupported module result'}
    end
    self.modules[name]=result;return result
  end
  -- A module that fails, is missing or closes a cycle fails its requiring
  -- module at the require call (architecture §4.3).
  local function load_module(name,reload)
    local native=require('typeql.native')
    if self.loading[name] then
      local chain={}
      for index=#requiring,1,-1 do
        table.insert(chain,1,requiring[index])
        if requiring[index]==name then break end
      end
      chain[#chain+1]=name
      error(located('cyclic module dependency: '..table.concat(chain,' -> ')),0)
    end
    if not self.trusted then sandbox.model_module(name) end
    local parent=#requiring>0
    requiring[#requiring+1]=name
    self.direct_failure=nil
    local values=table.pack(pcall(execute_module,name,reload))
    requiring[#requiring]=nil
    if values[1] then return table.unpack(values,2,values.n) end
    local failure,direct,recorded=values[2],self.direct_failure,self.recorded_failure
    self.direct_failure=nil;self.recorded_failure=nil
    if not parent or rawequal(failure,direct) or rawequal(failure,recorded) or native.error_code(failure) then error(failure,0) end
    -- One cause is reported once, at its origin: a located failure keeps the
    -- absolute position of the failing module (Lua abbreviates long source
    -- names). A failure without a position is located at the require call.
    local cause=native.error_cause(failure)
    local source,line,rest=cause:match('^([^\n]-%.lua):(%d+): (.*)$')
    local path=package.searchpath(name,package.path)
    path=path and paths.absolute(path)
    if source and source:sub(1,3)=='...' and path and path:sub(-(#source-3))==source:sub(4) then source=path end
    if source and source:sub(1,1)=='/' or source and source:match('^%a:[/\\]') then
      error(source..':'..line..': '..rest,0)
    end
    error(located("require '"..name.."' failed: "..cause),0)
  end

  function self.module(name)
    return load_module(name)
  end
  function self.project()
    if not self.built then
      self.built = true
      local ok, result = xpcall(function() return require('typeql.runtime.definitions').load(entrypoint,load_module) end,require('typeql.native').capture_failure)
      if ok then self.value = result else self.failure = result end
    end
    if self.failure then error(self.failure, 0) end
    return self.value
  end

  function self.require(name)
    return load_module(name)
  end
  function self.environment(values) return sandbox.environment(function(name) return self.require(name) end,values,self.trusted) end
  function self.activate()
      require('typeql.runtime.definitions').set_module_loader(load_module)
  end
  self.activate()
  return self
end
return M
