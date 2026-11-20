-- Namespace references, export facts and executed file-use facts. Rust alone
-- resolves Names and ranks domains; Lua keeps no candidate catalogue or priority.
local M={}
local J=require('typeql.json')
local declarations=require('typeql.runtime.declarations')
local spaces=setmetatable({}, {__mode='k'})
local views=setmetatable({}, {__mode='k'})
local projects=setmetatable({}, {__mode='k'})
local file_imports={}
local methods={}
local function D() return require('typeql.dimensions.core') end
local function project() return require('typeql.project').implicit() end
local function copy(t) local out={};for k,v in pairs(t or {}) do out[k]=v end;return out end
function M.begin_request() file_imports={};projects=setmetatable({}, {__mode='k'}) end
function M.begin_file(path)
  path=require('typeql.paths').absolute(path);file_imports[path]=J.array();declarations.file_scope(path,file_imports[path],true)
end
function M.project(value)
  value=value or project();projects[value]=projects[value] or {project=value,spaces={}}
  return projects[value]
end
function M.state(value) return spaces[value] or views[value] end
function M.is(value) return M.state(value)~=nil end
function M.restore(state)
  state.published={}
  local value=setmetatable({}, {
    __index=function(self,key)
      if methods[key] then return methods[key] end
      local ns=spaces[self]
      if type(key)~='string' then return nil end
      local published=ns.published[key]
      if published~=true then
        local result=require('typeql.native').request{operation='storage',method='namespace_callable',namespace=ns.name,name=key}
        if result~=J.null then return require('typeql.runtime.definitions').namespace_function(result,published) end
      end
      return declarations.returned_dimension{ Name={namespace=ns.name,name=key} }
    end,
    __newindex=function(self,name,value)
      local ns=spaces[self];local where=D().scope.location()
      local valid=declarations.export(self,name,value,where)
      if valid and ns.published[name]==nil then ns.published[name]=type(value)=='function' and value or true end
    end,__metatable=false})
  spaces[value]=state;M.project(state.project).spaces[state.name]=value
  return value
end
local function namespace(name,borrowed)
  assert(type(name)=='string' and name~='' and not name:find('\0',1,true),'namespace name must be a non-empty string')
  local p=project();local value=M.project(p).spaces[name]
  if value then
    local state=spaces[value]
    if state and state.borrowed and not borrowed then
      state.borrowed=nil
      declarations.namespace(value,p,name,D().scope.location())
    end
    return value
  end
  value=M.restore{name=name,project=p,borrowed=borrowed}
  declarations.namespace(value,p,name,D().scope.location(),borrowed)
  return value
end
function M.namespace(name) return namespace(name,false) end
function M.get(_,name) return M.namespace(name) end
M.file_namespace=require('typeql.native').file_context(function(path,name)
  assert(name==nil or type(name)=='string','file namespace name must be a string')
  return M.namespace(name==nil and path or 'file-named:'..J.encode(J.array{path,name}))
end)
M.set_default_namespace=require('typeql.native').file_use(function(path,ns)
  assert(spaces[ns],'default requires an original namespace')
  declarations.default_namespace(path,spaces[ns].name)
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
  views[object]={project=state.project,namespace=state.namespace,source=state.source,views=chain};return object
end
local function names(values) local out=J.array();for i,name in ipairs(values) do out[i]=name end;return out end
for _,key in ipairs{'only','hide'} do methods[key]=function(self,value) return view(self,{[key]=names(value)}) end end
for _,key in ipairs{'rename','prefix','suffix'} do methods[key]=function(self,value) return view(self,{[key]=value}) end end
function M.restore_view(state)
  local value=namespace(state.namespace,true)
  for _,options in ipairs(state.views or {}) do value=view(value,options) end
  return value
end
function M.source_columns(source)
  local object=setmetatable({}, {__index=methods,__newindex=function() error('source column views are immutable') end,__metatable=false})
  views[object]={project=require('typeql.source').state(source).project,source=source,views=J.array()};return object
end
M.ns=M.namespace
local function normalize(value,options)
  local state=as_view(value)
  if options then state=as_view(view(value,options)) end
  local chain=J.array()
  for i,original in ipairs(state.views) do
    local fact=copy(original)
    assert(fact.map==nil,'namespace map has been removed')
    chain[i]=fact
  end
  return {namespace=state.namespace,views=chain}
end
M.use=require('typeql.native').file_use(function(path,value,options)
  path=require('typeql.paths').absolute(path)
  local imports=file_imports[path] or J.array();file_imports[path]=imports
  local fact=normalize(value,options);local where=D().scope.location();fact.definition={path=where.path,line=where.line}
  imports[#imports+1]=fact
  declarations.file_scope(path,imports)
  return M.namespace(as_view(value).namespace)
end)
function methods:include(value)
  assert(spaces[self],'include requires a namespace')
  declarations.namespace_include(self,normalize(value),D().scope.location())
  return self
end
return M
