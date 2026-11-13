-- Runtime exports and source locations are captured here. Rust owns graph
-- identity, aliases, components, inclusions, indexes and cached Explorer views.
local D=require('typeql.dimensions.core')
local I=require('typeql.inspection')
local J=require('typeql.json')
local S=D.sets
local N=require('typeql.namespaces')
local native=require('typeql.native')
local M={}
local registrations=setmetatable({}, {__mode="k"})
local active_registry
function M.end_request() active_registry=nil;registrations=setmetatable({}, {__mode='k'}) end
-- Raw registry addresses are Lua runtime metadata. Compare handles without
-- rebuilding inspection/catalog metadata or calling the semantic engine.
local function exports(registry)
  local out,seen={},{}
  local function visit(value,path)
    if D.is(value) or type(value)=="function" then out[path]=value
    elseif require('typeql.util').is_plain(value) and not seen[value] then
      seen[value]=true
      for name,child in pairs(value) do if type(name)=="string" then visit(child,path.."."..name) end end
      seen[value]=nil
    end
  end
  for _,name in ipairs{"base","dimensions","metrics","tables","queries"} do visit(registry[name],name) end
  return out
end
local function same(a,b)
  for path,value in pairs(a) do if b[path]~=value then return false end end
  for path,value in pairs(b) do if a[path]~=value then return false end end
  return true
end
local function definition(value)
  local d=I.definition(value)
  return d and {path=d.path,line=d.line}
end
function M.ensure(registry)
  local definitions=package.loaded['typeql.runtime.definitions']
  if definitions and definitions.is_restored(registry) and N.revision(registry.project)==0 and N.model_revision(registry.project)==0 then
    local ready=native.request{operation='explorer',method='ready'}
    if ready.ready then return ready.version end
  end
  local revision=N.model_revision(registry.project)
  local namespace_revision=N.revision(registry.project)
  local inventory=exports(registry)
  local published={}
  local function stamp(value)
    if not D.is(value) then return end
    local ok,state=pcall(D.state,value)
    if ok then
      published[value]=state.graph_revision or 0
      for _,decl in ipairs(state.catalog or {}) do
        local state=D.state(decl);published[decl]=state.graph_revision or 0
      end
    end
  end
  for _,value in pairs(inventory) do stamp(value) end
  local previous=registrations[registry]
  if active_registry==registry and previous and previous.revision==revision and previous.namespace_revision==namespace_revision and same(previous.exports,inventory) and same(previous.published,published) then return previous.version end
  local function remember(version)
    active_registry=registry
    registrations[registry]={revision=N.model_revision(registry.project),published=published,namespace_revision=N.revision(registry.project),exports=inventory,version=version}
    return version
  end
  local semantic_values={}
  local semantic_seen={}
  local function collect(value)
    if semantic_seen[value] then return end;semantic_seen[value]=true
    semantic_values[#semantic_values+1]=value
    if D.is(value) then local ok,state=pcall(D.state,value)
      if ok then for _,decl in ipairs(state.catalog or {}) do collect(decl) end end
    end
  end
  for _,value in pairs(inventory) do collect(value) end
  for _,ns in pairs(N.project(registry.project).spaces) do for _,value in pairs(N.state(ns).values) do collect(value) end end
  local _,semantic_ids=N.prepare_semantic_ids(semantic_values)
  local ctx=I.add_registry(I.context(registry.project),registry)
  local data={dimensions=J.array(),declarations=J.array(),aliases=J.object(),namespaces=N.catalog(registry.project)}
  local values,by_path={},{}
  local function key(value) local t=D.type_of(value);values[#values+1]=t;return S.state(t).key end
  for _,item in ipairs(ctx.dimensions) do
    local path=item.path
    if path then by_path[path]=D.type_of(item.value) end
    local group=path and path:match('^types%.') and 0 or path and path:match('^base%.') and 1 or 2
    data.dimensions[#data.dimensions+1]={type=key(item.value),rank=group*2+(S.state(D.type_of(item.value)).alias_of and 1 or 0),
      link={name=S.name(item.value),path=path,typeAlias=not D.is_group_result(item.value),exports=N.metadata(registry.project,item.value),semanticId=semantic_ids[item.value] or N.semantic_id(item.value),description=S.state(item.value).description,definition=definition(item.value)}}
  end
  for value,entry in pairs(ctx.exports) do
    local s=D.state(value)
    if s.declaration and s.domain and s.type then
      data.declarations[#data.declarations+1]={domain=key(s.domain),result=key(s.type),link={name=s.name,path=entry.path,
        description=s.doc,invertible=s.inverse==true,exports=N.metadata(registry.project,value),semanticId=semantic_ids[value] or N.semantic_id(value),
        identityRequest=D.identity_reference_inputs(value),definition=definition(value)}}
    end
  end
  for value,path in pairs(ctx.paths) do if S.is(value) then data.aliases[path]=key(value) end end
  for path,value in pairs(ctx.registryPaths) do if S.is(value) then data.aliases[path]=key(value) end end
  local req,preferred=S.prepare('graph_nodes',nil,nil,{types=values})
  req.operation='explorer';req.method='prepare';req.registration=data
  local topology=native.request(req)
  topology=S.decode({value=topology,nodes=J.array()},preferred)
  if topology.ready then return remember(topology.version) end
  local roots={}
  for _,entry in ipairs(topology.nodes) do
    roots[#roots+1]=assert(by_path[entry.path] or S.from_key(entry.type,topology),'missing Rust graph type')
  end
  D.prepare_display_forms(ctx.scope,roots)
  local nodes,dimensions=J.array(),J.array()
  for _,entry in ipairs(topology.nodes) do
    local t=assert(by_path[entry.path] or S.from_key(entry.type,topology),'missing Rust graph type')
    local link=I.type_link(t,ctx)
    local shape=S.state(t)
    -- The display link abbreviates named types. Supply their composition as
    -- presentation metadata without resolving or traversing graph identities.
    if not link.parts and (shape.tag=='union' or shape.tag=='product') then
      link.operator=shape.tag;link.parts=J.array()
      if shape.tag=='product' then
        if shape.fields then link.fieldNames=J.array() end
        for _,field in ipairs(S.components(t)) do
          link.parts[#link.parts+1]=I.type_link(field.type,ctx)
          if link.fieldNames then link.fieldNames[#link.fieldNames+1]=field.name end
        end
      else for _,part in ipairs(shape.parts) do link.parts[#link.parts+1]=I.type_link(part,ctx) end end
    end
    link.id=entry.id;link.path=entry.path~=J.null and entry.path or link.path
    link.description=shape.description;link.definition=definition(t) or link.definition
    nodes[#nodes+1]=link;dimensions[#dimensions+1]={id=entry.id,type=entry.type}
  end
  return remember(native.request{operation='explorer',method='publish',nodes=nodes,dimensions=dimensions,mapping=topology.mapping}.version)
end
function M.build(registry)
  M.ensure(registry)
  return native.request{operation='explorer',method='graph'}
end
-- Each metadata operation sees fresh source snapshots; nested reads share them.
local ensure=M.ensure
function M.ensure(...) return require('typeql.ast').read_sources(ensure,...) end
return M
