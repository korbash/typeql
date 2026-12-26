-- Namespace references, export facts and executed file-use facts. Rust alone
-- resolves Names and ranks domains; Lua keeps no candidate catalogue or priority.
local M={}
local J=require('typeql.json')
local declarations=require('typeql.runtime.declarations')
local native=require('typeql.native')
local spaces=setmetatable({}, {__mode='k'})
local views=setmetatable({}, {__mode='k'})
local registry={}
local callable_exports={}
local file_imports={}
local methods={}
local sets=require('typeql.dimensions.set')
local function D() return require('typeql.dimensions.core') end
local function copy(t) local out={};for k,v in pairs(t or {}) do out[k]=v end;return out end
-- Names declared outside a saved module or exported call.
local declared={}
function M.begin_request() file_imports={};registry={};declared={} end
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
local function object_member(ns,key,on_call,receiver)
  local published=ns.published[key]
  local definitions=require('typeql.runtime.definitions')
  local module=definitions.executing_module()
  if published and published.module==module and published.fn then return published.fn end
  local function resolve()
    local current=native.namespace_callable(ns.name,key)
    if current and not rawequal(current,J.null) then return current end
  end
  local current
  if not published and (module or callable_exports[ns.name] and callable_exports[ns.name][key]) then
    current=resolve()
  end
  local lookup_site=D().scope.location()
  local function call(_,...)
    if on_call and rawequal((...),receiver) then return on_call(_,...) end
    return definitions.call_namespace(ns.name,key,resolve(),lookup_site,...)
  end
  if current then
    return definitions.namespace_reference(current,call)
  end
  return declarations.returned_dimension({Name={kind='object',value={namespace=ns.name,name=key}}},
    call)

end
local function publish(self,name,value,where)
  local ns=spaces[self]
  local valid=declarations.export(self,name,value,where or D().scope.location())
  if valid and ns.published[name]==nil then ns.published[name]={module=require('typeql.runtime.definitions').executing_module(),
    fn=type(value)=='function' and value or nil} end
end
function M.restore(state)
  state.published={}
  local value=setmetatable({}, sets.install_operators({
    __index=function(self,key)
      if not declarations.text(key) then return declarations.invalid('namespace object name must be a string') end
      local method=methods[key]
      if not method then return object_member(spaces[self],key) end
      local object=object_member(spaces[self],key,function(_,...)
        if rawequal((...),self) then return method(...) end
        return declarations.invalid('attempt to call a dimension value')
      end,self)
      if type(object)~='function' then return object end
      return function(...)
        if rawequal((...),self) then return method(...) end
        return object(...)
      end
    end,
    __newindex=publish,__metatable=false},'namespace'))
  spaces[value]=state;registry[state.name]=value
  return value
end
-- `tq.namespace` declares the namespace in every module that calls it; Rust
-- orders those declarations independently of which modules executed. A
-- reference (`tq.use`, a restored view) declares nothing.
local function namespace(name,borrowed,file)
  local err=native.namespace_name(name,file)
  if err then return declarations.invalid(err) end
  local value=registry[name]
  if not value then
    value=M.restore{name=name,borrowed=borrowed}
    if borrowed then declarations.namespace(value,name,D().scope.location(),true) end
  end
  if not borrowed then
    spaces[value].borrowed=nil
    -- A call may later be replayed without the caller's earlier declarations.
    local seen=require('typeql.runtime.definitions').declared_namespaces() or declared
    if not seen[name] then
      seen[name]=true
      declarations.namespace(value,name,D().scope.location())
    end
  end
  return value
end
--- Возвращает общее пространство имён проекта. В разных файлах можно добавлять
--- в него объекты и обращаться к ним по имени, например `shop.Item`.
--- Для импорта метрик в текущий файл вызовите `tq.use(shop)`.
function M.namespace(name) return namespace(name,false) end
-- The native wrapper combines path and optional name into the address.
--- Возвращает пространство имён по пути текущего файла и необязательному имени.
--- Например, `tq.file_namespace()` и `tq.file_namespace("storage")` дают разные пространства.
--- Для импорта их метрик используйте `tq.use`.
M.file_namespace=native.file_context(function(path)
  if type(path)=='table' then return declarations.invalid(path.message,path.site) end
  return namespace(path,false,true)
end,'tq.file_namespace')
--- Задаёт пространство по умолчанию для публикации метрик в этом файле.
--- Чтобы читать его метрики, используйте `tq.use` или `:with_namespace`.
M.set_default_namespace=native.file_default(function(path,top_level,ns)
  if type(path)=='table' then return declarations.invalid(path.message,path.site) end
  declarations.default_namespace(path,top_level,ns)
end,'tq.set_default_namespace')
local function as_view(value)
  local ns=spaces[value]
  if ns then return {namespace=ns.name,views=J.array()} end
  return views[value]
end
local view_mt=sets.install_operators({
  __index=function(self,name)
    return declarations.invalid_read(self,methods[name],'cannot read objects through a namespace view')
  end,
  __newindex=function() declarations.invalid('namespace views are immutable') end,
  __metatable=false,
},'namespace')
-- A view created by user code (consumer is its creating call) is validated at
-- that call, whether or not it is used; restored views were validated before.
local function view(value,options,consumer)
  local state=as_view(value)
  if not state then return declarations.invalid('expected a namespace or namespace view') end
  local chain=J.array();for i,v in ipairs(state.views) do chain[i]=v end
  chain[#chain+1]=options
  local object=setmetatable({}, view_mt)
  views[object]={namespace=state.namespace,views=chain}
  if consumer and state.namespace then
    local fact=J.array();for i,original in ipairs(chain) do fact[i]=copy(original) end
    declarations.namespace_view({namespace=state.namespace,views=fact},consumer,D().scope.location())
  end
  return object
end
for _,key in ipairs{'only','hide','rename','prefix','suffix'} do
  methods[key]=function(self,value)
    local options,err=native.namespace_options(key,value)
    if err then return declarations.invalid(err) end
    return view(self,options,'namespace view')
  end
end
-- A captured namespace has a fresh facade at each cross-file invocation.
function M.detached(value)
  local ns=spaces[value]
  if ns then
    local old=registry[ns.name]
    local result=M.restore{name=ns.name,borrowed=ns.borrowed}
    registry[ns.name]=old
    declarations.namespace(result,ns.name,D().scope.location(),true)
    return result
  end
  return M.restore_view(views[value])
end
function M.restore_view(state)
  local value=namespace(state.namespace,true,true)
  for _,options in ipairs(state.views or {}) do value=view(value,options) end
  return value
end
local function normalize(value,options)
  if type(value)=='string' then
    local err=native.namespace_name(value)
    if err then return nil,err end
    value=namespace(value,true)
  end
  local state=as_view(value)
  if not state or not state.namespace then return nil,'expected a namespace or namespace view' end
  if options~=nil then
    local err
    options,err=native.namespace_options(nil,options)
    if err then return nil,err end
    state=as_view(view(value,options,'tq.use'))
  end
  local chain=J.array()
  for i,original in ipairs(state.views) do
    chain[i]=copy(original)
  end
  return {namespace=state.namespace,views=chain}
end
--- Импортирует метрики в текущий файл и возвращает исходное пространство имён
--- для доступа к объектам. Вызывается на верхнем уровне файла.
--- Можно передать имя, пространство или его представление. Параметры `only`,
--- `hide`, `rename`, `prefix` и `suffix` действуют только на метрики.
M.use=native.file_use(function(path,value,options)
  if type(path)=='table' then return declarations.invalid(path.message,path.site) end
  path=require('typeql.paths').absolute(path)
  local imports=file_imports[path] or J.array();file_imports[path]=imports
  local fact,err=normalize(value,options)
  if err then return declarations.invalid(err) end
  local where=D().scope.location();fact.definition={path=where.path,line=where.line}
  imports[#imports+1]=fact
  declarations.file_scope(path,imports)
  -- normalize validated a string name; an object may be a file namespace.
  return namespace(fact.namespace,true,true)
end,'tq.use')
function methods:include(value)
  if not spaces[self] then return declarations.invalid('include requires a namespace') end
  local fact,err=normalize(value)
  if err then return declarations.invalid(err) end
  declarations.namespace_include(self,fact,D().scope.location())
  return self
end
local destinations=setmetatable({}, {__mode='k'})
local function publish_fields(view,name,value,where)
  local destination=destinations[view]
  declarations.export(destination[1],name,value,where or D().scope.location(),destination[3])
end
function M.publisher(value)
  if spaces[value] then return publish end
  if destinations[value] then return publish_fields end
end
function methods:with_fields_in(fields)
  local destination=declarations.field_destination(self,fields,D().scope.location())
  local view=setmetatable({}, sets.install_operators({__index=function()
    return declarations.invalid('cannot read objects through with_fields_in')
  end,__newindex=publish_fields,__metatable=false},'namespace'))
  destinations[view]={self,fields,destination}
  return view
end
function M.detached_destination(value)
  local destination=destinations[value]
  if destination then
    return methods.with_fields_in(M.detached(destination[1]),M.detached(destination[2]))
  end
end
return M
