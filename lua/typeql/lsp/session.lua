-- One workspace generation in the language server. Project modules are loaded
-- in a private require graph, so unsaved modules never replace package.loaded.
local M = {}
local paths = require('typeql.paths')
local sandbox = require('typeql.lsp.sandbox')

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
      return function() name=next(names,name);if name then return name,lookup(name) end end
    end,
    __metatable='TypeQL registry',
  })
  require('typeql.runtime.definitions').scope_alias(result,value,function() return not changes.dirty end)
  return result
end

function M.new(overlays)
  local self = { modules = {}, module_inputs={}, loading = {}, overlays = {}, snapshots = {}, pending = {}, dependencies = {} }
  local entrypoint=os.getenv("TYPEQL_PROJECT_MODULE") or "project"
  local namespace=entrypoint:match("^(.*)%.")
  self.namespace=namespace
  for _, overlay in ipairs(overlays or {}) do
    local path = file_path(overlay.uri)
    local name = path and (module_name(path) or '__typeql_buffer_'..path)
    if name then
      self.overlays[name] = { path = path, source = overlay.source, offsets = overlay.probe_offsets }
      if overlay.source then require('typeql.dimensions.scope').set_source(path,overlay.source) end
    end
  end

  local function load_module(name)
    if self.modules[name] ~= nil then
      require('typeql.native').request{operation='storage',method='input_group_merge',inputs=self.module_inputs[name] or {}}
      return self.modules[name]
    end
    if self.loading[name] then error("cyclic module dependency " .. name, 0) end
    local overlay = self.overlays[name]
    local path = overlay and overlay.path or package.searchpath(name, package.path)
    if path then path=paths.normalize(path) end
    sandbox.allow_module(name,path)
    local standard=sandbox.standard_module(name)
    if standard then return standard end
    if name=="typeql" or name:match("^typeql%.") or not path then
      if path then self.dependencies[path] = true end
      return require(name)
    end
    self.dependencies[path] = true
    local native=require('typeql.native')
    native.request{operation='storage',method='input_group_begin'}
    self.loading[name]=true
    local ok,result=pcall(function()
    native.observe(path,overlay and overlay.source)
    local source = overlay and overlay.source
    if not source then
      local input = assert(io.open(path, "rb"))
      source = input:read("*a"); input:close()
    end
    local environment = self.environment()
    require('typeql.dimensions.scope').set_source(path,source)
    local offsets=overlay and overlay.offsets
    if not offsets then
      local index=require('typeql.dimensions.scope').binding_index(path)
      offsets=index.offsets
      require('typeql.dimensions.scope').set_index(path,index.scopes)
    end
    if offsets then
      local probe_name = "__typeql_lsp_capture"
      while source:find(probe_name, 1, true) do probe_name = probe_name .. "_" end
      local snapshots = {}
      self.snapshots[path] = snapshots
      self.pending[path]=snapshots
      environment[probe_name] = function(offset)
        local entries = snapshots[offset] or {}
        snapshots[offset] = entries
        -- Keep the first executions in loops, as runtime evaluation has no
        -- user-selected iteration. Bound retained environments per statement.
        if #entries < 8 then
          entries[#entries + 1] = environment_at(3, debug.getinfo(2, "f"))
        end
      end
      source = instrument(source, offsets, probe_name)
    end
    local chunk = assert(load(source, "@" .. path, "t", environment))
    return require('typeql.runtime.definitions').with_inputs(chunk)
    end)
    self.loading[name] = nil
    self.module_inputs[name]=native.request{operation='storage',method='input_group_end'}
    if not ok then error(result, 0) end
    if result == nil then result = true end
    self.modules[name] = result
    return result
  end

  function self.module(name)
    self.building=true
    local ok,value=pcall(load_module,name)
    self.building=false
    if not ok then error(value,0) end
    return value
  end
  function self.project()
    if not self.built then
      self.built, self.building = true, true
      local ok, result = pcall(function() return require('typeql.runtime.definitions').load(entrypoint,load_module) end)
      self.building = false
      if ok then self.value = result else self.failure = tostring(result) end
    end
    if self.failure then error(self.failure, 0) end
    return self.value
  end

  local function project_factory(options)
    -- Option tables can contain mixin functions and mutable values. They
    -- deliberately use a fresh project instead of an unsafe cache key.
    if options ~= nil then return load_module(entrypoint)(options) end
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

  function self.environment(values) return sandbox.environment(self.require,values) end
  require('typeql.runtime.definitions').set_environment(self.environment(),self.require)
  self.evaluated_functions={}
  function self.capture_functions(path,line)
    local registry=self.value
    if not registry then return end
    local function run(fn)
      if type(fn)~='function' or self.evaluated_functions[fn] then return end
      self.evaluated_functions[fn]=true
      pcall(fn)
    end
    local metric_helper = false
    for _,group in ipairs{'queries','metrics'} do
      for _,fn in pairs(registry[group] or {}) do
        if type(fn)=='function' then
          local info=debug.getinfo(fn,'S')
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

function M.flush(self)
  if not require('typeql.native').request{operation='storage',method='reuse_allowed'} then
    self.pending={}
    return
  end
  local definitions=require('typeql.runtime.definitions')
  definitions.begin_scopes()
  for path,snapshots in pairs(self.pending) do
    for offset,entries in pairs(snapshots) do
      local name=module_name(path) or '__typeql_buffer_'..path
      for ordinal,snapshot in ipairs(entries) do definitions.save_scope(path,offset,ordinal,snapshot,self.module_inputs[name]) end
    end
    self.snapshots[path]=nil
  end
  self.pending={}
end

function M.for_request(request)
  if not request._session then
    local repaired = request.syntax and request.syntax.runtime_source
    request._session = M.new { {
      uri = request.uri, source = type(repaired) == "string" and repaired or request.source,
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
    local source=request.syntax.runtime_source or request.source
    local previous=session.overlays[name]
    if not previous or previous.source~=source then
      session.modules[name]=nil
      session.overlays[name]={path=path,source=source,offsets=request.syntax.probe_offsets}
    end
  end
  local saved=require('typeql.runtime.definitions').load_scope(path,request.syntax.probe_offset)
  if #saved>0 then
    pcall(session.project)
    return saved,path,nil
  end
  local ok,failure
  if name == (os.getenv("TYPEQL_PROJECT_MODULE") or "project") then ok,failure=pcall(session.project)
  else
    ok,failure=pcall(session.module,name)
    if ok and not (session.snapshots[path] and session.snapshots[path][request.syntax.probe_offset]) then ok,failure=pcall(session.project) end
  end
  local snapshots = session.snapshots[path]
  if snapshots and not snapshots[request.syntax.probe_offset] then
    session.capture_functions(path,request.position.line+1)
  end
  return snapshots and snapshots[request.syntax.probe_offset] or {}, path, not ok and tostring(failure) or nil
end

return M
