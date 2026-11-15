local source_open=io.open -- Module loading is distinct from user byte I/O.
-- One command-local require graph over saved modules. Only the SDK is loaded
-- into package.loaded.
local M = {}
local paths = require('typeql.paths')
local sandbox = require('typeql.lsp.sandbox')
local current_session

local function file_path(uri)
  return paths.from_uri(tostring(uri or ''))
end

local function module_name(path)
  if not path then return nil end
  for template in package.path:gmatch('[^;]+') do
    template=paths.absolute(template)
    local prefix,suffix=template:match('^(.-)%?(.*)$')
    if prefix and path:sub(1,#prefix)==prefix and path:sub(-#suffix)==suffix then
      local name=path:sub(#prefix+1,#path-#suffix):gsub('/init$',''):gsub('/','.')
      return name
    end
  end
end

function M.executing(path)
  return current_session and (current_session.building or current_session.loading[module_name(path) or '__typeql_file_'..path]) or false
end

function M.new(failures,retry_modules,read_only)
  local self = { modules = {}, module_ids={}, module_events={}, loading = {}, paths = {}, dependencies = {} }
  self.read_only=read_only==true
  current_session=self
  local retries={};for _,name in ipairs(retry_modules or {}) do retries[name]=true end
  local entrypoint=os.getenv("TYPEQL_PROJECT_MODULE") or "project"
  local namespace=entrypoint:match("^(.*)%.")
  self.namespace=namespace
  function self.instrument_callable(expression) return expression end
  local function load_module(name,force)
    local native=require('typeql.native')
    if retries[name] then force=true;retries[name]=nil end
    if force then self.modules[name]=nil end
    if self.modules[name]~=nil then
      return self.modules[name]
    end
    if self.loading[name] then error('cyclic module dependency '..name,0) end
    local path=self.paths[name] or package.searchpath(name,package.path)
    if path then path=paths.absolute(path) end
    sandbox.allow_module(name,path)
    local standard=sandbox.standard_module(name);if standard then return standard end
    if name=='typeql' or name:match('^typeql%.') then if path then self.dependencies[path]=true end;return require(name) end
    -- Resolution is an observed input too: creating an earlier candidate must
    -- invalidate this module even when the previously selected file is intact.
    for template in (name:match('^__typeql_file_') and '' or package.path):gmatch('[^;]+') do
      local candidate=paths.absolute((template:gsub('%?',name:gsub('%.','/'))))
      native.observe(candidate)
      if candidate==path then break end
    end
    if not path then return require(name) end
    self.dependencies[path]=true
    native.observe(path)
    if failures and failures[name] then error(failures[name],0) end
    local info=native.request{operation='storage',method='module_get',name=name,path=path}
    local definitions=require('typeql.runtime.definitions')
    local cached=(info.last_good or not force) and info.value and info.value~=require('typeql.json').null
    if cached then
      native.request{operation='catalog',method='restore'}
      local ok,value=pcall(function()
        local value=definitions.get(info.value,true)
        definitions.remember_module(value,info.id,name)
        return value
      end)
      if ok then
        self.modules[name]=value;self.module_ids[name]=info.id
        return value
      end
      if info.last_good then error(value,0) end
    end
    self.loading[name]=true
    local compiled_source
    local executing=false
    local ok,result=pcall(function()
      local syntax=native.request{operation='storage',method='syntax_state',path=path}
      local source=syntax.source
      if type(source)~='string' then local input=assert(source_open(path,'rb'));source=input:read('*a');input:close() end
      native.observe(path,source)
      if syntax.errors and #syntax.errors>0 then
        source=info.last_good and syntax.last_good_source or syntax.runtime_source
        assert(type(source)=='string','Syntax error cannot be localized in '..path)
        native.request{operation='storage',method='runtime_source',path=path,source=source}
      end
      local environment=self.environment()
      compiled_source=source
      require('typeql.dimensions.scope').set_source(path,source)
      local chunk=assert(load(source,'@'..path,'t',environment))
      if self.builder then native.emit{operation='transport',method='module_executing',name=name,path=path};executing=true end
      require('typeql.namespaces').begin_file(path)
      local value=definitions.with_observations(chunk,name,path)
      require('typeql.runtime.declarations').flush()
      return value
    end)
    if not ok then require('typeql.runtime.declarations').discard_pending() end
    if executing then native.emit{operation='transport',method='module_finished',name=name,success=ok} end
    self.loading[name]=nil
    if not ok then error(result,0) end
    if result==nil then result=true end
    self.module_events[#self.module_events+1]={name=name,path=path,executed=true,conservative=info.policy and info.policy.conservative or {}}
    definitions.mark_module(result,name)
    -- Runtime-only modules retain their actual values in this command, not
    -- saved callable facades or constructor memo entries.
    local cacheable,value=false
    if not self.read_only then cacheable,value=pcall(definitions.publish,result,'@module:'..name,true) end
    M.flush(self,path)
    if cacheable and not self.read_only then
      local id=native.request{operation='storage',method='module_put',name=name,path=path,value=value,conservative=info.policy.conservative,requires=info.policy.imports}
      self.module_ids[name]=id;definitions.remember_module(result,id,name)
    else
      if not self.read_only then native.request{operation='storage',method='observe_effect',event='module.opaque'} end
      self.module_events[#self.module_events].conservative={'unsupported module result'}
    end
    if cacheable and not self.read_only then result=definitions.wrap_module(result,compiled_source) end
    self.modules[name]=result;return result
  end

  function self.module(name,force)
    self.building=true
    local ok,value=pcall(load_module,name,force)
    self.building=false
    if not ok then error(value,0) end
    return value
  end
  function self.project(force)
    if failures and failures[entrypoint] then error(failures[entrypoint],0) end
    if not self.built then
      self.built, self.building = true, true
      local ok, result = xpcall(function() return require('typeql.runtime.definitions').load(entrypoint,load_module,force,not self.read_only) end,debug.traceback)
      self.building = false
      if ok then self.value = result else self.failure = result end
    end
    if self.failure then error(self.failure, 0) end
    return self.value
  end

  function self.require(name)
    return load_module(name)
  end
  function self.document(uri)
    local path=file_path(uri)
    local name=module_name(path)
    if name==entrypoint then return self.project() end
    if not name and path then
      name='__typeql_file_'..path
      self.paths[name]=path
    end
    if name then return load_module(name) end
  end

  function self.environment(values) return sandbox.environment(function(name) return self.require(name) end,values) end
  function self.activate()
    current_session=self
    require('typeql.runtime.definitions').set_environment(self.environment(),self.require,self.instrument_callable,load_module)
  end
  self.activate()
  return self
end
function M.finish() current_session=nil end

function M.flush() end

return M
