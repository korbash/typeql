local source_open=io.open -- Module loading is distinct from user byte I/O.
-- One workspace generation in the language server. Project modules are loaded
-- in a private require graph, so unsaved modules never replace package.loaded.
local M = {}
local paths = require('typeql.paths')
local sandbox = require('typeql.lsp.sandbox')
local current_session
local live_versions={}
local live_exports={}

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

function M.is_schema_uri(uri) return module_name(file_path(uri))~=nil end
function M.executing(path)
  return current_session and (current_session.building or current_session.loading[module_name(path) or '__typeql_buffer_'..path]) or false
end

-- Called by a probe in the original lexical scope. Injected statements add no
-- newlines, so declaration locations and SQL snapshot links keep their lines.
local function environment_at(level, info)
  local values, present = {}, {}
  local index = 1
  while true do
    local name, value = debug.getlocal(level, index)
    if name == nil then break end
    if not name:match("^%(") then
      values[name], present[name] = value, true
    end
    index = index + 1
  end
  index = 1
  while true do
    local name, value = debug.getupvalue(info.func, index)
    if name == nil then break end
    if not present[name] then values[name], present[name] = value, true end
    index = index + 1
  end
  local parent = values._ENV or _G
  values._ENV = nil
  -- A reconstructed callable resolves its original captures through _ENV.
  -- Preserve those lexical bindings in nested probes as well: pairs(snapshot)
  -- cannot see values inherited through the environment's metatable.
  for name in pairs(rawget(parent, '__typeql_locals') or {}) do
    if not present[name] then values[name], present[name] = parent[name], true end
  end
  values.__typeql_locals=present
  return setmetatable(values, { __index = function(_, key)
    if not present[key] then return parent[key] end
  end })
end

local function instrument(source, offsets, name)
  local chunks, previous = {}, 0
  for _, offset in ipairs(offsets or {}) do
    assert(type(offset) == "number" and offset >= previous and offset <= #source,
      "invalid runtime probe offset")
    chunks[#chunks + 1] = source:sub(previous + 1, offset)
    chunks[#chunks + 1] = ";" .. name .. "(" .. offset .. ");"
    previous = offset
  end
  chunks[#chunks + 1] = source:sub(previous + 1)
  return table.concat(chunks)
end

local function copy_registries(value, seen, changes)
  if not require('typeql.util').is_plain(value) then return value end
  if seen[value] then return seen[value] end
  changes=changes or {dirty=false}
  local result,loaded,values={},{},{}
  seen[value] = result
  local function lookup(name)
    if not loaded[name] then loaded[name]=true;values[name]=copy_registries(value[name],seen,changes) end
    return values[name]
  end
  setmetatable(result,{
    __index=function(_,name) return lookup(name) end,
    __newindex=function(_,name,child) changes.dirty=true;loaded[name]=true;values[name]=child end,
    __len=function() local n=0;while lookup(n+1)~=nil do n=n+1 end;return n end,
    __pairs=function()
      local names={};for name in pairs(value) do names[name]=true end
      for name in pairs(loaded) do names[name]=values[name]~=nil or nil end
      local name
      return function()
        while true do
          name=next(names,name);if name==nil then return end
          local value=lookup(name);if value~=nil then return name,value end
        end
      end
    end,
    __metatable='TypeQL registry',
  })
  require('typeql.runtime.definitions').scope_alias(result,value,function() return not changes.dirty end)
  return result
end

function M.new(overlays,failures,retry_modules,read_only)
  local self = { modules = {}, module_ids={}, module_inputs={}, module_events={}, loading = {}, overlays = {}, snapshots = {}, pending = {}, required_offsets = {}, dependencies = {} }
  current_session=self
  local retries={};for _,name in ipairs(retry_modules or {}) do retries[name]=true end
  local entrypoint=os.getenv("TYPEQL_PROJECT_MODULE") or "project"
  local namespace=entrypoint:match("^(.*)%.")
  self.namespace=namespace
  for _, overlay in ipairs(overlays or {}) do
    local path = file_path(overlay.uri)
    local name = path and (module_name(path) or '__typeql_buffer_'..path)
    if name then
      self.overlays[name] = { path = path, source = overlay.source, runtime_source=overlay.runtime_source, offsets = overlay.probe_offsets }
      if overlay.source then require('typeql.dimensions.scope').set_source(path,overlay.source) end
    end
  end

  function self.capture(path,offset)
    require('typeql.dimensions.scope').note_location(path,debug.getinfo(3,'l').currentline)
    local snapshots=self.snapshots[path] or {};self.snapshots[path]=snapshots
    local entries=snapshots[offset] or {};snapshots[offset]=entries
    if #entries<8 then
      entries[#entries+1]=environment_at(4,debug.getinfo(3,'f'))
      local pending=self.pending[path] or {};self.pending[path]=pending;pending[offset]=entries
    end
  end
  function self.instrument_callable(expression,path,binding,environment)
    local offsets={}
    for _,offset in ipairs(require('typeql.dimensions.scope').binding_index(path).offsets or {}) do
      if offset>=(binding.body_start or binding.start) and offset<binding['end'] then offsets[#offsets+1]=offset end
    end
    local probe='__typeql_lsp_bound_capture';while expression:find(probe,1,true) do probe=probe..'_' end
    environment[probe]=function(offset) self.capture(path,offset) end
    local chunks,previous={},0
    for _,offset in ipairs(offsets) do
      local relative=#expression-(binding['end']-offset)
      if relative>=previous and relative<=#expression then chunks[#chunks+1]=expression:sub(previous+1,relative);chunks[#chunks+1]=';'..probe..'('..offset..');';previous=relative end
    end
    chunks[#chunks+1]=expression:sub(previous+1);return table.concat(chunks)
  end
  local function load_module(name,force)
    local native=require('typeql.native')
    if retries[name] then force=true;retries[name]=nil end
    if force then self.modules[name]=nil end
    if self.modules[name]~=nil then
      native.request{operation='storage',method='input_group_merge',inputs=self.module_ids[name] and {self.module_ids[name]} or self.module_inputs[name] or {}}
      return self.modules[name]
    end
    if self.loading[name] then error('cyclic module dependency '..name,0) end
    local overlay=self.overlays[name]
    local path=overlay and overlay.path or package.searchpath(name,package.path)
    if path then path=paths.absolute(path) end
    sandbox.allow_module(name,path)
    local standard=sandbox.standard_module(name);if standard then return standard end
    if name=='typeql' or name:match('^typeql%.') then if path then self.dependencies[path]=true end;return require(name) end
    native.request{operation='storage',method='input_group_begin',isolated=true}
    -- Resolution is an observed input too: creating an earlier candidate must
    -- invalidate this module even when the previously selected file is intact.
    for template in (name:match('^__typeql_buffer_') and '' or package.path):gmatch('[^;]+') do
      local candidate=paths.absolute((template:gsub('%?',name:gsub('%.','/'))))
      native.observe(candidate)
      if candidate==path then break end
    end
    if not path then native.request{operation='storage',method='input_group_end'};return require(name) end
    self.dependencies[path]=true
    native.observe(path,overlay and overlay.source)
    if failures and failures[name] then native.request{operation='storage',method='input_group_end'};error(failures[name],0) end
    local info=native.request{operation='storage',method='module_get',name=name,path=path,offsets=self.required_offsets[path]}
    local definitions=require('typeql.runtime.definitions')
    local version=info.version and require('typeql.json').encode(info.version)
    if info.last_good and live_exports[name] and live_versions[name]==version then
      native.request{operation='storage',method='input_group_end'}
      native.request{operation='storage',method='input_group_merge',inputs={info.id}}
      self.modules[name]=live_exports[name];self.module_ids[name]=info.id;self.module_inputs[name]=info.inputs
      return self.modules[name]
    end
    local cached=(info.last_good or not force) and info.value and info.value~=require('typeql.json').null
    if cached and not info.last_good and not read_only then
      local ok,reusable=pcall(definitions.module_reuse,info.value)
      if not ok or not reusable then cached=false end
    end
    if cached then
      native.request{operation='catalog',method='restore'}
      local ok,value=pcall(function()
        local value=definitions.get(info.value,true)
        definitions.remember_module(value,info.id,name)
        return value
      end)
      if ok then
        native.request{operation='storage',method='input_group_end'}
        native.request{operation='storage',method='input_group_merge',inputs={info.id}}
        self.modules[name]=value;live_exports[name]=value;self.module_ids[name]=info.id;self.module_inputs[name]=info.inputs
        live_versions[name]=version
        return value
      end
      if info.last_good then native.request{operation='storage',method='input_group_end'};error(value,0) end
    end
    self.loading[name]=true
    native.module_begin(path)
    local compiled_source
    local ok,result=pcall(function()
      local source=overlay and (type(overlay.runtime_source)=='string' and overlay.runtime_source or overlay.source)
      if not source then local input=assert(source_open(path,'rb'));source=input:read('*a');input:close() end
      native.observe(path,overlay and overlay.source,overlay and overlay.source or source)
      local syntax=native.request{operation='storage',method='syntax_state',path=path}
      if syntax.errors and #syntax.errors>0 then
        source=info.last_good and syntax.last_good_source or syntax.runtime_source
        assert(type(source)=='string','Syntax error cannot be localized in '..path)
        native.request{operation='storage',method='runtime_source',path=path,source=source}
      end
      local environment=self.environment()
      compiled_source=source
      require('typeql.dimensions.scope').set_source(path,source)
      local index=require('typeql.dimensions.scope').binding_index(path)
      local offsets=syntax.errors and #syntax.errors>0 and index.offsets or overlay and overlay.offsets or index.offsets
      require('typeql.dimensions.scope').set_index(path,index.scopes)
      if offsets then
        local probe='__typeql_lsp_capture';while source:find(probe,1,true) do probe=probe..'_' end
        environment[probe]=function(offset) current_session.capture(path,offset) end
        source=instrument(source,offsets,probe)
      end
      local value=definitions.with_inputs(assert(load(source,'@'..path,'t',environment)),name,path)
      do
        -- A completed module also proves which top-level branches did not
        -- run. Replace captures from an earlier execution with empty scopes;
        -- uncalled function bodies still acquire captures through invocation.
        local snapshots=self.snapshots[path] or {};self.snapshots[path]=snapshots
        local pending=self.pending[path] or {};self.pending[path]=pending
        for _,offset in ipairs(index.module_offsets) do
          if not snapshots[offset] then
            local entries={setmetatable({}, {__index=environment})}
            snapshots[offset]=entries;pending[offset]=entries
          end
        end
      end
      return value
    end)
    self.loading[name]=nil
    if not ok then native.request{operation='storage',method='input_group_end'};error(result,0) end
    if result==nil then result=true end
    self.module_events[#self.module_events+1]={name=name,path=path,executed=true,conservative=info.policy and info.policy.conservative or {}}
    self.module_inputs[name]=native.request{operation='storage',method='input_group_peek'}
    definitions.mark_module(result,name)
    local cacheable,value=pcall(definitions.publish,result,'@module:'..name,true)
    M.flush(self,path)
    local inputs=native.request{operation='storage',method='input_group_end'}
    self.module_inputs[name]=inputs
    if cacheable and native.request{operation='storage',method='reuse_allowed'} then
      local id=native.request{operation='storage',method='module_put',name=name,path=path,value=value,inputs=inputs,conservative=info.policy.conservative,requires=info.policy.imports}
      self.module_ids[name]=id;definitions.remember_module(result,id,name)
      native.request{operation='storage',method='input_group_merge',inputs={id}}
    else
      native.request{operation='storage',method='input_group_merge',inputs=inputs}
      native.request{operation='storage',method='observe_effect',event='module.opaque'}
      self.module_events[#self.module_events].conservative={'unsupported module result'}
    end
    native.request{operation='storage',method='syntax_mark',path=path}
    if cacheable then result=definitions.wrap_module(result,compiled_source) end
    self.modules[name]=result;live_exports[name]=result;return result
  end

  function self.module(name)
    self.building=true
    local ok,value=pcall(load_module,name)
    self.building=false
    if not ok then error(value,0) end
    return value
  end
  function self.project(force)
    if failures and failures[entrypoint] then error(failures[entrypoint],0) end
    if not self.built then
      self.built, self.building = true, true
      local ok, result = xpcall(function() return require('typeql.runtime.definitions').load(entrypoint,load_module,force) end,debug.traceback)
      self.building = false
      if ok then self.value = result;self.module_inputs[entrypoint]=require("typeql.runtime.definitions").model_inputs() or self.module_inputs[entrypoint] else self.failure = result end
    end
    if self.failure then error(self.failure, 0) end
    return self.value
  end

  local function project_factory(options)
    -- Option tables can contain mixin functions and mutable values. They
    -- deliberately use a fresh project instead of an unsafe cache key.
    if options ~= nil then return require("typeql.runtime.definitions").fresh_call(load_module(entrypoint),options) end
    -- Registry tables are ordinary mutable Lua tables. A consumer may rename
    -- or replace their entries without changing another buffer's namespace;
    -- only immutable metrics and the project graph are shared.
    return copy_registries(self.project(), {})
  end

  function self.require(name)
    if name == entrypoint then return project_factory end
    return load_module(name)
  end
  function self.document(uri)
    local path=file_path(uri)
    local name=module_name(path)
    if name==entrypoint then return self.project() end
    if not name and path then
      name='__typeql_buffer_'..path
      self.overlays[name]=self.overlays[name] or {path=path}
    end
    if name then return load_module(name) end
  end

  function self.environment(values) return sandbox.environment(function(name) return current_session.require(name) end,values) end
  require('typeql.runtime.definitions').set_environment(self.environment(),self.require,self.instrument_callable,load_module)
  self.evaluated_functions={}
  function self.capture_functions(path,line)
    local registry=self.value
    if not registry then return end
    local function run(fn)
      if type(fn)~='function' or self.evaluated_functions[fn] then return end
      self.evaluated_functions[fn]=true
      pcall(require('typeql.runtime.definitions').fresh_call,fn)
    end
    local metric_helper = false
    for _,group in ipairs{'queries','metrics'} do
      for _,fn in pairs(registry[group] or {}) do
        if type(fn)=='function' then
          local saved=require('typeql.runtime.definitions').function_info(fn)
          local info=saved and {source='@'..saved.path,linedefined=saved.line,lastlinedefined=saved.last} or debug.getinfo(fn,'S')
          local source=paths.source(info.source):gsub('^%./','')
          if path:sub(-#source)==source and line>=info.linedefined and line<=info.lastlinedefined then
            run(fn)
            if group == 'metrics' then metric_helper = true end
          end
        end
      end
    end
    -- Metric helpers acquire their arguments through actual query calls.
    if metric_helper and (not sandbox.enabled() or os.getenv("TYPEQL_LSP_CAPTURE_REGISTRY")=="1") then
      for _,name in ipairs(registry.queries and registry.queries.names or {}) do run(registry.queries[name]) end
    end
  end
  return self
end
function M.committed(self)
  local native=require('typeql.native')
  for name,id in pairs(self.module_ids) do
    live_versions[name]=require('typeql.json').encode(native.request{operation='storage',method='module_version',id=id})
  end
end

function M.flush(self,only_path)
  if not require('typeql.native').request{operation='storage',method='reuse_allowed'} then self.pending={};return {} end
  local definitions=require('typeql.runtime.definitions');definitions.begin_scopes()
  for path,snapshots in pairs(self.pending) do
    if not only_path or path==only_path then
      local name=module_name(path) or '__typeql_buffer_'..path
      for offset,entries in pairs(snapshots) do for ordinal,snapshot in ipairs(entries) do
        definitions.save_scope(path,offset,ordinal,snapshot,self.module_inputs[name],false,ordinal==#entries)
      end end
      -- The VM still needs its live observations for the current
      -- request. Publishing a scope must not force a second execution just to
      -- recover those same locals from storage.
      self.pending[path]=nil
    end
  end
end

function M.for_request(request)
  if not request._session then
    local repaired = request.syntax and request.syntax.runtime_source
    request._session = M.new { {
      uri = request.uri, source = request.source, runtime_source=repaired,
      probe_offsets = request.syntax and request.syntax.probe_offsets,
    } }
  end
  return request._session
end

function M.runtime(request)
  local session = M.for_request(request)
  local path = file_path(request.uri)
  if not path or type(request.syntax.probe_offset) ~= "number" then return nil end
  local name=module_name(path)
  if not name then
    name='__typeql_buffer_'..path
    local source=request.source
    local repaired=type(request.syntax.runtime_source)=='string' and request.syntax.runtime_source or nil
    local previous=session.overlays[name]
    if not previous or previous.source~=source or previous.runtime_source~=repaired then
      session.modules[name]=nil
      session.overlays[name]={path=path,source=source,runtime_source=repaired,offsets=request.syntax.probe_offsets}
    end
  end
  local saved=require('typeql.runtime.definitions').load_scope(path,request.syntax.probe_offset)
  if #saved>0 then
    return saved,path,nil
  end
  -- A module load needs its top-level captures. Only the requested probe
  -- requires a body capture; unexecuted function bodies must not force every
  -- ordinary import to execute the module again.
  local in_function=false
  for _,binding in ipairs(require('typeql.dimensions.scope').binding_index(path).functions or {}) do
    if request.syntax.probe_offset>=(binding.body_start or binding.start) and request.syntax.probe_offset<binding['end'] then in_function=true;break end
  end
  session.required_offsets[path]=not in_function and {request.syntax.probe_offset} or nil
  local ok,failure
  if name == (os.getenv("TYPEQL_PROJECT_MODULE") or "project") then ok,failure=pcall(session.project)
  else
    ok,failure=pcall(session.module,name)
    if ok and not (session.snapshots[path] and session.snapshots[path][request.syntax.probe_offset]) then ok,failure=pcall(session.project) end
  end
  local snapshots = session.snapshots[path]
  if not (snapshots and snapshots[request.syntax.probe_offset]) then
    session.capture_functions(path,request.position.line+1)
    snapshots=session.snapshots[path]
  end
  return snapshots and snapshots[request.syntax.probe_offset] or {}, path, not ok and failure or nil
end

return M
