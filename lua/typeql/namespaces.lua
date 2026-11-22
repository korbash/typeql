-- Namespace references, export facts and executed file-use facts. Rust alone
-- resolves Names and ranks domains; Lua keeps no candidate catalogue or priority.
local M={}
local J=require('typeql.json')
local declarations=require('typeql.runtime.declarations')
local spaces=setmetatable({}, {__mode='k'})
local views=setmetatable({}, {__mode='k'})
local registry={}
local callable_exports={}
local file_imports={}
local methods={}
local function D() return require('typeql.dimensions.core') end
local function copy(t) local out={};for k,v in pairs(t or {}) do out[k]=v end;return out end
function M.begin_request() file_imports={};registry={} end
function M.saved_callables(exports)
  callable_exports={}
  for _,export in ipairs(exports) do
    local entries=callable_exports[export.namespace]
    if not entries then entries={};callable_exports[export.namespace]=entries end
    entries[export.name]=export
  end
end
function M.begin_file(path)
  path=require('typeql.paths').absolute(path);file_imports[path]=J.array();declarations.file_scope(path,file_imports[path])
end
function M.state(value) return spaces[value] or views[value] end
function M.is(value) return M.state(value)~=nil end
local function object_member(ns,key)
  local published=ns.published[key]
  if published~=true then
    local definitions=require('typeql.runtime.definitions')
    if published then return definitions.namespace_function(published) end
    local exports=callable_exports[ns.name]
    local saved=exports and exports[key]
    if saved and saved.owner~=definitions.executing_module() then
      return definitions.namespace_function(nil,saved)
    end
  end
  return declarations.returned_dimension{ Name={kind='object',value={namespace=ns.name,name=key}} }
end
local function callable_member(receiver,method,object)
  local function call(...)
    if rawequal((...),receiver) then return method(...) end
    if type(object)=='function' then return object(...) end
    error('attempt to call a dimension value',2)
  end
  if type(object)=='function' then return call end
  local mt=copy(getmetatable(object))
  mt.__call=function(_,...) return call(...) end
  return setmetatable(object,mt)
end
function M.restore(state)
  state.published={}
  local value=setmetatable({}, {
    __index=function(self,key)
      if type(key)~='string' then return nil end
      local object=object_member(spaces[self],key)
      local method=methods[key]
      if method then return callable_member(self,method,object) end
      return object
    end,
    __newindex=function(self,name,value)
      local ns=spaces[self];local where=D().scope.location()
      local valid=declarations.export(self,name,value,where)
      if valid and ns.published[name]==nil then ns.published[name]=type(value)=='function' and value or true end
    end,__metatable=false})
  spaces[value]=state;registry[state.name]=value
  return value
end
local function namespace(name,borrowed)
  assert(type(name)=='string' and name~='' and not name:find('\0',1,true),'namespace name must be a non-empty string')
  local value=registry[name]
  if value then
    local state=spaces[value]
    if state and state.borrowed and not borrowed then
      state.borrowed=nil
      declarations.namespace(value,name,D().scope.location())
    end
    return value
  end
  value=M.restore{name=name,borrowed=borrowed}
  declarations.namespace(value,name,D().scope.location(),borrowed)
  return value
end
function M.namespace(name) return namespace(name,false) end
-- The native wrapper combines path and optional name into the address.
M.file_namespace=require('typeql.native').file_context(function(path,name)
  return M.namespace(path)
end)
M.set_default_namespace=require('typeql.native').file_use(function(path,ns)
  assert(spaces[ns],'default requires an original namespace')
  declarations.default_namespace(path,spaces[ns].name)
end)
local function as_view(value)
  if type(value)=='string' then value=M.namespace(value) end
  local ns=spaces[value]
  if ns then return {namespace=ns.name,views=J.array()} end
  return assert(views[value],'expected a namespace or namespace view')
end
local function view(value,options)
  local state=as_view(value);local chain=J.array();for i,v in ipairs(state.views) do chain[i]=v end
  chain[#chain+1]=options
  local object=setmetatable({}, {__index=methods,__newindex=function() error('namespace views are immutable') end,__metatable=false})
  views[object]={namespace=state.namespace,source=state.source,views=chain};return object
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
  views[object]={source=source,views=J.array()};return object
end
local function normalize(value,options)
  local state=as_view(value)
  if options then state=as_view(view(value,options)) end
  local chain=J.array()
  for i,original in ipairs(state.views) do
    chain[i]=copy(original)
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
function methods:with_fields_in(fields)
  local destination=declarations.field_destination(self,fields,D().scope.location())
  return setmetatable({}, {__newindex=function(_,name,value)
    declarations.export(self,name,value,D().scope.location(),destination)
  end,__metatable=false})
end
return M
