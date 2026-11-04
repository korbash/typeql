-- Project declaration catalogs. Namespace identity never depends on a source file.
local M={}
local source=require('typeql.paths').source(debug.getinfo(1,'S').source)
local projects=setmetatable({}, {__mode='k'})
local spaces=setmetatable({}, {__mode='k'})
local imports=setmetatable({}, {__mode='k'})
local proxies=setmetatable({}, {__mode='k'})
local serial=0
local function_ids=setmetatable({}, {__mode='k'})
local anonymous_function_ids=setmetatable({}, {__mode='k'})
local register
function M.function_id(value) return function_ids[value] or anonymous_function_ids[value] end
function M.restore_function(value,id) function_ids[value]=id end
function M.restore_member(namespace,name,value)
  local ns=spaces[namespace];local ps=M.project(ns.project)
  local entries=ps.members[value] or {};ps.members[value]=entries
  local path='namespaces.'..ns.name..'.'..name
  for _,entry in ipairs(entries) do if entry.path==path then return end end
  local definition=ns.definitions[name]
  entries[#entries+1]={namespace=ns.name,name=name,path=path,definition={path=definition.path,line=definition.line}}
end
local function D() return require('typeql.dimensions.core') end
local function E() return require('typeql.metric') end
local function sorted(t) local out={};for k in pairs(t) do out[#out+1]=k end;table.sort(out);return out end
local function identifier(name)
  assert(type(name)=='string' and name:match('^[%a_][%w_]*$'),'namespace and export names must be identifiers')
end
function M.is(value) return spaces[value]~=nil or imports[value]~=nil or proxies[value]~=nil end
function M.state(value) return spaces[value] or imports[value] end
function M.restore(state)
  local value=setmetatable({}, {
    __index=function(self,key) return spaces[self].values[key] end,
    __pairs=function(self) return pairs(spaces[self].values) end,
    __newindex=function(self,key,member) register(self,key,member,D().scope.location(source)) end,
    __metatable=false,
  })
  spaces[value]=state
  local ps=M.project(state.project)
  ps.spaces[state.name]=value
  local found=false;for _,name in ipairs(ps.order) do if name==state.name then found=true;break end end
  if not found then ps.order[#ps.order+1]=state.name end
  return value
end
function M.project(project)
  local state=require('typeql.project').state(project)
  if projects[project] and projects[project].state~=state then projects[project]=nil end
  projects[project]=projects[project] or {state=state,project=project,revision=0,spaces={},order={},members=setmetatable({}, {__mode='k'})}
  return projects[project]
end
function M.revision(project) return M.project(project).revision end
function M.model_revision(project) return M.project(project).model_revision or 0 end
local function changed(ps,value)
  ps.revision=ps.revision+1;ps.index=nil;ps.import_indexes=nil;ps.import_index_count=0
end
-- A temporary formula cannot alter the published namespace catalogue. Only
-- exported owners, their shared catalogues and indexed declarations invalidate it.
function M.model_changed(project,value,catalog)
  local ps=projects[project]
  if ps and (ps.members[value] or ps.index_members and ps.index_members[value]
    or catalog and ps.catalogues and ps.catalogues[catalog]) then
    ps.model_revision=(ps.model_revision or 0)+1;ps.index=nil;ps.import_indexes=nil
    local definitions=package.loaded['typeql.runtime.definitions'];if definitions then definitions.model_changed(value) end
  end
end
function M.get(project,name)
  local value=assert(M.project(project).spaces[name],'unknown namespace '..tostring(name))
  return value
end
function M.semantic_id(value)
  if not D().is(value) and type(value)~='function' then return tostring(value) end
  return require('typeql.native').request{operation='namespaces',method='semantic_id',
    value=require('typeql.runtime.declarations').reference(value)}
end

function M.prepare_semantic_ids(values)
  local J=require('typeql.json')
  local references=J.array()
  for i,value in ipairs(values) do references[i]=require('typeql.runtime.declarations').reference(value) end
  local result=require('typeql.native').request{operation='namespaces',method='semantic_ids',values=references}
  local ids={};for i,value in ipairs(values) do ids[value]=result[i] end
  return result,ids
end

register=function(namespace,key,value,location)
  identifier(key)
  local ns=spaces[namespace]
  local previous=ns.values[key]
  if previous~=nil then
    if rawequal(previous,value) then return end
    local definition=ns.definitions[key]
    error('duplicate export '..ns.name..'.'..key..'; previous definition at '..definition.path..':'..definition.line,3)
  end
  assert(D().is(value) or type(value)=='function','namespace exports must be dimensions, metrics or functions')
  local ps=M.project(ns.project)
  ns.values[key]=value;ns.definitions[key]=location
  local entries=ps.members[value] or {};ps.members[value]=entries
  entries[#entries+1]={namespace=ns.name,name=key,path='namespaces.'..ns.name..'.'..key,
    definition={path=location.path,line=location.line}}
  require('typeql.runtime.declarations').export(namespace,key,value,location)
  changed(ps,namespace)
end
function M.namespace(project,name)
  identifier(name)
  local ps=M.project(project)
  if ps.spaces[name] then return ps.spaces[name] end
  local location=D().scope.location(source)
  local state={name=name,project=project,values={},definitions={},imports={}}
  local value=M.restore(state)
  state.id=require('typeql.runtime.declarations').namespace(value,project,name,location)
  changed(ps)
  return value
end
function M.export(project,spec)
  local location=D().scope.location(source)
  for _,name in ipairs(sorted(spec)) do
    local namespace=M.namespace(project,name)
    for _,key in ipairs(sorted(spec[name])) do register(namespace,key,spec[name][key],location) end
  end
  return spec
end
-- The executor owns declaration catalogs; queries only decode their references.
local function build_index(ps)
  if ps.index then return end
  ps.import_indexes=nil
  ps.catalogues=setmetatable({}, {__mode='k'})
  for _,name in ipairs(ps.order) do for _,value in pairs(spaces[ps.spaces[name]].values) do
    local ok,st=pcall(D().state,value)
    if ok and st.catalog then ps.catalogues[st.catalog]=true end
  end end
  local result=require('typeql.native').request{operation='namespaces',method='project_index',
    project=require('typeql.runtime.declarations').reference(ps.project)}
  local definitions=require('typeql.runtime.definitions')
  local function decode(entries)
    local values={}
    for i,entry in ipairs(entries) do values[i]={value=definitions.get(entry.value),name=entry.name,namespace=entry.namespace,path=entry.path} end
    return values
  end
  ps.index,ps.owned,ps.scoped={},{},{}
  ps.index_members=setmetatable({}, {__mode='k'})
  for _,slot in ipairs{'index','metadata'} do ps[slot]={};for id,entries in pairs(result[slot]) do
    local value=definitions.get(tonumber(id));ps[slot][value]=entries;ps.index_members[value]=true
  end end
  for name,entries in pairs(result.owned) do ps.owned[name]=decode(entries) end
  for name,entries in pairs(result.scoped) do ps.scoped[name]=decode(entries) end
end

function M.entries(namespace)
  local ns=assert(spaces[namespace],'expected a namespace')
  local ps=M.project(ns.project);build_index(ps)
  return ps.scoped[ns.name]
end
function M.import_namespaces(project,spec)
  local ps=M.project(project)
  for name,names in pairs(spec) do
    local namespace=M.get(project,name)
    assert(type(names)=='table','namespace imports must be a list')
    for _,dependency in ipairs(names) do M.get(project,dependency) end
    spaces[namespace].imports=names
    require('typeql.runtime.declarations').namespace_metadata(namespace,require('typeql.json').array(names))
  end
  changed(ps)
end
local function expand(list)
  local json=require('typeql.json')
  local objects,ids,nodes,roots={}, {},json.array(),json.array()
  local function add(value)
    if ids[value] then return ids[value] end
    local id=#objects+1;ids[value]=id;objects[id]=value
    local node={id=id,dependencies=json.array()};nodes[#nodes+1]=node
    local ns=spaces[value]
    for _,name in ipairs(ns.imports) do node.dependencies[#node.dependencies+1]=add(M.get(ns.project,name)) end
    return id
  end
  for _,value in ipairs(list) do roots[#roots+1]=add(value) end
  local result=require('typeql.native').request{operation='namespaces',method='expand',nodes=nodes,roots=roots}
  local values={};for i,id in ipairs(result) do values[i]=objects[id] end;return values
end

function M.metadata(project,value)
  if not project or not projects[project] then return nil end
  local ps=projects[project];build_index(ps)
  return ps.metadata[value]
end
function M.aliases(value,context)
  local selected=M.selected(context)
  local index=M.import_index(context)
  if not index then return nil end
  local json=require('typeql.json')
  if not index.aliases then
    index.aliases=json.array()
    for _,entry in ipairs(index.entries) do
      index.aliases[#index.aliases+1]={namespace=entry.namespace,name=entry.name,path=entry.path,
        semantic_id=M.semantic_id(entry.value),priority=entry.priority}
    end
  end
  local entries=index.aliases
  local result=require('typeql.native').request{operation='namespaces',method='aliases',semantic_id=M.semantic_id(value),entries=entries}
  if #result==0 then return nil end
  for _,entry in ipairs(result) do entry.priority=nil;entry.semantic_id=nil end
  return result
end

function M.describe(project,spec)
  changed(M.project(project))
  for name,description in pairs(spec) do
    local ns=spaces[M.get(project,name)]
    ns.description=description.description
    ns.title=description.title
    ns.layer=description.layer
    require('typeql.runtime.declarations').namespace_metadata(M.get(project,name),nil,description)
  end
end
function M.catalog(project)
  local out=require('typeql.json').array()
  if not project then return out end
  local ps=M.project(project);build_index(ps)
  for _,name in ipairs(ps.order) do
    local ns=spaces[ps.spaces[name]]
    local dependencies=require('typeql.json').array()
    for _,dependency in ipairs(ns.imports) do dependencies[#dependencies+1]=dependency end
    local owned={};for _,item in ipairs(ps.owned[name]) do owned[item.path]=true end
    local entry={name=name,title=ns.title,description=ns.description,layer=ns.layer,imports=dependencies,
      exports=require('typeql.json').array(),metricCount=0,functionCount=0}
    local formulas,functions={},{}
    for _,key in ipairs(sorted(ns.values)) do
      local value=ns.values[key]
      local def=require('typeql.inspection').definition(value) or ns.definitions[key]
      local exported={name=key,path='namespaces.'..name..'.'..key,definition={path=def.path,line=def.line},
        exportDefinition={path=ns.definitions[key].path,line=ns.definitions[key].line},
        kind=type(value)=='function' and 'function' or 'dimension',metrics=require('typeql.json').array()}
      if type(value)=='function' then
        exported.semanticId=M.semantic_id(value)
        if not functions[value] then functions[value]=true;entry.functionCount=entry.functionCount+1 end
      else
        local ok,st=pcall(D().state,value)
        if not ok then st={} end
        if st.declaration then exported.kind='metric' end
        local declarations=st.declaration and {value} or st.catalog or {}
        for _,decl in ipairs(declarations) do
          local state=D().state(decl)
          local metric_path=state.declaration and (st.declaration and exported.path or exported.path..'.'..state.name)
          if state.declaration and owned[metric_path] then
            local id=M.semantic_id(decl)
            if not formulas[id] then formulas[id]=true;entry.metricCount=entry.metricCount+1 end
            local location=require('typeql.inspection').definition(decl) or def
            exported.metrics[#exported.metrics+1]={name=state.name,semanticId=id,
              path=metric_path,
              definition={path=location.path,line=location.line}}
          end
        end
      end
      if exported.kind~='metric' or #exported.metrics>0 then entry.exports[#entry.exports+1]=exported end
    end
    out[#out+1]=entry
  end
  return out
end
function M.use(list)
  assert(type(list)=='table' and #list>0,'use expects an ordered list of namespaces')
  local order,seen={},{}
  local project
  for _,ns in ipairs(list) do
    local state=assert(spaces[ns],'use expects namespaces from project:namespace')
    assert(not project or project==state.project,'namespaces belong to different projects');project=state.project
    if not seen[ns] then seen[ns]=true;order[#order+1]=ns end
  end
  local roots=order;order=expand(order)
  serial=serial+1
  local bundle=setmetatable({}, {__index=function(self,key)
    local state=imports[self]
    local ps=M.project(state.project)
    if state.revision~=ps.revision then
      state.order=expand(state.roots);state.revision=ps.revision;state.exports=nil
    end
    if not state.exports then
      local names,by_name={},{}
      for _,ns in ipairs(state.order) do names[spaces[ns].name]=ns end
      local level,seen=state.roots,{}
      while #level>0 do
        local current={}
        for _,ns in ipairs(level) do
          for name,value in pairs(spaces[ns].values) do
            if not by_name[name] then
              current[name]=current[name] or {};current[name][#current[name]+1]=value
            end
          end
        end
        for name,values in pairs(current) do by_name[name]=values end
        local next_level={}
        for _,ns in ipairs(level) do seen[ns]=true end
        for _,ns in ipairs(level) do for _,name in ipairs(spaces[ns].imports) do
          local dependency=M.get(state.project,name)
          if not seen[dependency] then seen[dependency]=true;next_level[#next_level+1]=dependency end
        end end
        level=next_level
      end
      state.exports=by_name;state.names=names
    end
    if state.names[key] then return state.names[key] end
    local found,identity
    for _,value in ipairs(state.exports[key] or {}) do
      local id=M.semantic_id(value)
      assert(not found or identity==id,'ambiguous export '..key..'; qualify it with namespace.name')
      found=found or value;identity=id
    end
    return found
  end,__newindex=function() error('imports are immutable',2) end})
  imports[bundle]={order=order,roots=roots,serial=serial,project=project,revision=M.revision(project)}
  return bundle
end
function M.selected(context)
  local bundles={}
  for _,value in pairs(context and context.values or {}) do
    if imports[value] then bundles[#bundles+1]=imports[value] end
  end
  table.sort(bundles,function(a,b) return a.serial<b.serial end)
  local result,seen={},{}
  for _,bundle in ipairs(bundles) do
    local revision=M.revision(bundle.project)
    if bundle.revision~=revision then
      bundle.order=expand(bundle.roots);bundle.revision=revision;bundle.exports=nil
    end
    for _,ns in ipairs(bundle.order) do
      if not seen[ns] then seen[ns]=true;result[#result+1]=ns end
    end
  end
  return result
end
-- Import data is shared by every lexical context with the same ordered
-- namespace selection. Local declarations are deliberately resolved separately.
function M.import_index(context,wanted)
  local selected=M.selected(context)
  if #selected==0 then return nil end
  local ps=M.project(spaces[selected[1]].project);build_index(ps)
  if (ps.import_index_count or 0)>=128 then ps.import_indexes=nil;ps.import_index_count=0 end
  ps.import_indexes=ps.import_indexes or {}
  local cache=ps.import_indexes
  for _,ns in ipairs(selected) do cache[ns]=cache[ns] or {};cache=cache[ns] end
  local indexes={}
  for _,ns in ipairs(selected) do
    local owner=M.project(spaces[ns].project);build_index(owner);indexes[owner]=owner.index
  end
  local valid=cache.value~=nil
  for owner,index in pairs(indexes) do if not cache.value or cache.value.indexes[owner]~=index then valid=false end end
  if valid then return cache.value end
  local result={entries={},by_name={},visible={},selected=selected,indexes=indexes}
  local priorities={}
  for priority,ns in ipairs(selected) do priorities[spaces[ns].name]=priority end
  for priority,ns in ipairs(selected) do for _,item in ipairs(M.entries(ns)) do
    local entry={value=item.value,name=item.name,namespace=item.namespace,path=item.path,
      priority=priorities[item.namespace] or priority}
    result.entries[#result.entries+1]=entry;result.visible[item.value]=true
    local keys={item.name,item.namespace..'.'..item.name,(item.path:gsub('^namespaces%.',''))}
    local seen={}
    for _,key in ipairs(keys) do if not seen[key] then
      seen[key]=true;result.by_name[key]=result.by_name[key] or {}
      result.by_name[key][#result.by_name[key]+1]=entry
    end end
  end end
  cache.value=result;ps.import_index_count=(ps.import_index_count or 0)+1;return result
end
function M.bound(ns,lookup,owner)
  local proxy=setmetatable({}, {__index=function(_,name) return lookup(name) end})
  proxies[proxy]={namespace=ns,lookup=lookup,owner=owner}
  return proxy
end
function M.members(value)
  if spaces[value] then return spaces[value].values end
  if imports[value] then
    local bundle=imports[value]
    local revision=M.revision(bundle.project)
    if bundle.revision~=revision then
      bundle.order=expand(bundle.roots);bundle.revision=revision;bundle.exports=nil
    end
    local out,names={},{}
    for _,ns in ipairs(imports[value].order) do for name in pairs(spaces[ns].values) do names[name]=true end end
    for name in pairs(names) do
      local ok,member=pcall(function() return value[name] end)
      if ok then out[name]=member end
    end
    for _,ns in ipairs(imports[value].order) do out[spaces[ns].name]=ns end
    return out
  end
  local proxy=proxies[value]
  if proxy then
    local out={}
    for _,entry in ipairs(M.entries(proxy.namespace)) do
      local prefix=proxy.owner and ('namespaces.'..spaces[proxy.namespace].name..'.'..proxy.owner..'.')
      if not prefix or entry.path:sub(1,#prefix)==prefix then
        local ok,metric=pcall(proxy.lookup,entry.name)
        if ok then out[entry.name]=metric end
      end
    end
    if not proxy.owner then for name,value in pairs(spaces[proxy.namespace].values) do
      if D().sets.is(value) and out[name]==nil then
        local ok,owner=pcall(proxy.lookup,name)
        if ok then out[name]=owner end
      end
    end end
    return out
  end
end
-- Each metadata operation sees fresh source snapshots; nested reads share them.
local aliases=M.aliases
function M.aliases(...) return require('typeql.ast').read_sources(aliases,...) end
local catalog=M.catalog
function M.catalog(...) return require('typeql.ast').read_sources(catalog,...) end
local prepare_semantic_ids=M.prepare_semantic_ids
function M.prepare_semantic_ids(...) return require('typeql.ast').read_sources(prepare_semantic_ids,...) end
return M
