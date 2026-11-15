-- Namespace references, export facts and executed file-use facts. Rust alone
-- resolves Names and ranks domains; Lua keeps no candidate catalogue or priority.
local M={}
local J=require('typeql.json')
local declarations=require('typeql.runtime.declarations')
local spaces=setmetatable({}, {__mode='k'})
local views=setmetatable({}, {__mode='k'})
local projects=setmetatable({}, {__mode='k'})
local function_ids=setmetatable({}, {__mode='k'})
local file_imports={}
local methods={}
local function D() return require('typeql.dimensions.core') end
local function project() return require('typeql.project').implicit() end
local function copy(t) local out={};for k,v in pairs(t or {}) do out[k]=v end;return out end
function M.begin_request() file_imports={};projects=setmetatable({}, {__mode='k'}) end
function M.begin_file(path)
  path=require('typeql.paths').absolute(path);file_imports[path]=J.array();declarations.file_scope(path,file_imports[path])
end
function M.project(value)
  value=value or project();projects[value]=projects[value] or {project=value,spaces={},order={},members=setmetatable({}, {__mode='k'}),revision=0}
  return projects[value]
end
function M.state(value) return spaces[value] or views[value] end
function M.is(value) return M.state(value)~=nil end
function M.function_id(value) return function_ids[value] end
function M.restore_function(value,id) function_ids[value]=id end
function M.restore_member() end
function M.revision(value) return M.project(value).revision end
function M.model_revision(value) return M.revision(value) end
function M.model_changed(value) if value then M.project(value).revision=M.project(value).revision+1 end end
local function request(method,ns,name)
  return require('typeql.native').request{operation='module_graph',method=method,project=declarations.reference(ns.project),namespace=ns.name,name=name}
end
function M.restore(state)
  state.values=state.values or {};state.definitions=state.definitions or {};state.imports=state.imports or {}
  local value=setmetatable({}, {
    __index=function(self,key)
      if methods[key] then return methods[key] end
      local ns=spaces[self]
      local result=request('namespace_member',ns,key)
      if result==J.null then return nil end
      local callable=ns.values[key]
      if type(callable)=='function' and require('typeql.native').request{operation='module_graph',method='resolve',value=declarations.symbol(callable)}==result then return callable end
      return require('typeql.runtime.definitions').get_reference(result)
    end,
    __newindex=function(self,name,value)
      local ns=spaces[self];local where=D().scope.location()
      local valid=declarations.export(self,name,value,where)
      if valid and type(value)=='function' and ns.values[name]==nil then ns.values[name]=value end
      local ps=M.project(ns.project);ps.revision=ps.revision+1
    end,
    __pairs=function(self)
      local ns=spaces[self];local members={}
      local names=require('typeql.native').request{operation='module_graph',method='namespace_names',namespace=ns.name,views=J.array()}
      for _,name in ipairs(names) do members[name]=self[name] end
      for name,value in pairs(ns.values) do if type(value)=='function' then members[name]=self[name] end end
      return pairs(members)
    end,__metatable=false})
  spaces[value]=state;local ps=M.project(state.project);ps.spaces[state.name]=value;ps.order[#ps.order+1]=state.name
  return value
end
function M.namespace(name)
  assert(type(name)=='string' and name~='' and not name:find('\0',1,true),'namespace name must be a non-empty string')
  local p=project();local ps=M.project(p);if ps.spaces[name] then return ps.spaces[name] end
  local value=M.restore{name=name,project=p}
  spaces[value].id=declarations.namespace(value,p,name,D().scope.location())
  return value
end
function M.get(_,name) return M.namespace(name) end
function M.import(namespace,name)
  return assert(M.namespace(namespace)[name],'no namespace export '..namespace..'.'..tostring(name))
end
M.file_namespace=require('typeql.native').file_context(function(path)
  path=require('typeql.paths').absolute(path)
  local root=require('typeql.paths').absolute(os.getenv('TYPEQL_ROOT') or '.')
  if path:sub(1,#root+1)==root..'/' then path=path:sub(#root+2) end
  path=path:gsub('^%./',''):gsub('%.lua$','')
  return M.namespace('file:'..path)
end)
local function as_view(value)
  if type(value)=='string' then value=M.namespace(value) end
  local ns=spaces[value]
  if ns then return {project=ns.project,namespace=ns.name,views=J.array()} end
  return assert(views[value],'expected a namespace or namespace view')
end
local function view(value,options)
  local state=as_view(value);local chain=J.array();for i,v in ipairs(state.views) do chain[i]=v end
  chain[#chain+1]=options
  local object=setmetatable({}, {__index=methods,__newindex=function() error('namespace views are immutable') end,__metatable=false})
  views[object]={project=state.project,namespace=state.namespace,views=chain};return object
end
local function names(values) local out=J.array();for i,name in ipairs(values) do out[i]=name end;return out end
for _,key in ipairs{'only','hide'} do methods[key]=function(self,value) return view(self,{[key]=names(value)}) end end
for _,key in ipairs{'rename','prefix','suffix','map'} do methods[key]=function(self,value) return view(self,{[key]=value}) end end
M.ns=M.namespace
local function normalize(value,options)
  local state=as_view(value)
  if options then state=as_view(view(value,options)) end
  local chain=J.array()
  for i,original in ipairs(state.views) do
    local fact=copy(original)
    if type(fact.map)=='function' then
      local mapping=J.object()
      local before=copy(fact);before.map=nil
      local current=J.array();for j,v in ipairs(chain) do current[j]=v end;current[#current+1]=before
      local selected=require('typeql.native').request{operation='module_graph',method='namespace_names',project=declarations.reference(state.project),namespace=state.namespace,views=current}
      for _,name in ipairs(selected) do
        local target=fact.map(name)
        if target~=nil then assert(type(target)=='string','namespace map must return a string or nil');mapping[name]=target end
      end
      fact.map=mapping
    end
    chain[i]=fact
  end
  return {namespace=state.namespace,views=chain}
end
M.use=require('typeql.native').file_use(function(path,value,options)
  path=require('typeql.paths').absolute(path)
  local imports=file_imports[path] or J.array();file_imports[path]=imports
  imports[#imports+1]=normalize(value,options)
  declarations.file_scope(path,imports)
end)
function methods:include(value)
  assert(spaces[self],'include requires a namespace')
  declarations.namespace_include(self,normalize(value),D().scope.location())
  return self
end
function M.entries(namespace) return request('namespace_entries',spaces[namespace]) end
function M.metadata(_,value)
  return require('typeql.native').request{operation='module_graph',method='namespace_exports',value=declarations.reference(value)}
end
function M.catalog(value)
  return require('typeql.native').request{operation='module_graph',method='namespace_catalog',project=declarations.reference(value or project())}
end
function M.semantic_id(value) return require('typeql.native').request{operation='module_graph',method='cell_identity',value=declarations.reference(value)} end
return M
