-- Fresh explorer responses over one loaded workspace generation.
local tq = require("typeql")
local json = require("typeql.json")
local query_document = require("typeql.query_document")
local metric = require("typeql.metric")
local D = require("typeql.dimensions.core")
local inspection = require("typeql.inspection")
local interaction = require("typeql.interaction")
local paths = require('typeql.paths')

local M = {}
local function description(value,options)
  local doc=inspection.describe(value,options)
  local function strip(d)
    d.namespaces=nil
    for _,child in ipairs(d.metrics or {}) do strip(child) end
    for _,child in pairs(d.references or {}) do strip(child) end
    for _,child in ipairs(d.callables or {}) do strip(child) end
  end
  strip(doc)
  return doc
end
function M.run(registry, args, request)
  if args[1] == "--warmup" then
    -- Ordinary SDK modules can return values without an Explorer project.
    if type(registry) ~= "table" or not registry.project then return { ready = false } end
    -- The worker loads the project before dispatching here. Prepare Explorer's
    -- graph in the same generation so the first open can reuse it.
    require('typeql.relationship_graph').ensure(registry)
    return { ready = true }
  end
local name = args[1] or "--catalog"
if name == '--compile' then
  local packet=json.decode(args[2])
  local selector=packet.selector or {}
  local base={path=selector.path,locator=selector.locator}
  local fn,fn_context,fn_title=M.resolve(registry,base,request)
  local signature,arguments
  local resolved={};for k,v in pairs(selector) do resolved[k]=v end
  if type(fn)=='function' then
    signature=inspection.describe(fn,{name=fn_title:match('([^.]+)$'),context=fn_context})
    arguments=packet.arguments or selector.arguments or json.object()
    resolved.arguments=arguments
  else
    arguments=packet.arguments or selector.arguments
    assert(not arguments or next(arguments)==nil,'dimension does not accept arguments')
  end
  local value,context,title=M.resolve(registry,resolved,request)
  local document=query_document.document(value,title,{context=context,name=title})
  require('typeql.relationship_graph').ensure(registry)
  document.generation=require('typeql.native').request({operation='storage',method='model_generation'})
  if signature then signature.typeLabel=document.inspection.typeLabel;signature.types=document.inspection.types end
  document.inspection=nil
  document.configuration={path=(packet.selector or {}).path,arguments=arguments or json.object(),signature=signature}
  for _,parameter in ipairs(signature and signature.parameters or {}) do
    if document.configuration.arguments[parameter.name]==nil then document.configuration.arguments[parameter.name]=parameter.default end
  end
  if document.configuration.path then document.configuration.code=interaction.code(document.configuration.path,signature,document.configuration.arguments) end
  return document
end
if name == '--namespaces' then return require('typeql.namespaces').catalog(registry.project) end

if name == "--explorer" then
  local packet=json.decode(args[2]);packet.operation='explorer'
  require('typeql.relationship_graph').ensure(registry)
  if packet.method=='open' then
    packet.document,packet.graphDocument=M.inspect(registry,packet.selector or {},request)
  end
  return require('typeql.native').request(packet)
end

if name == "--graph" then
  return require('typeql.relationship_graph').build(registry)
end

if name == "--catalog" then
  local catalog = json.array()
  local catalog_values={}
  local function relative_path(path)
    if not path then return nil end
    path=paths.absolute(path)
    local root=paths.absolute(os.getenv('TYPEQL_ROOT') or os.getenv('PWD') or '.'):gsub('/+$','')..'/'
    return path:sub(1,#root)==root and path:sub(#root+1) or path
  end
  local function source_path(value, group)
    local path
    if type(value) == "function" then
      path = inspection.definition(value).path
    else
      local definition = inspection.definition(value)
      path = definition and definition.path
    end
    return relative_path(path)
  end
  local function collect(entries, prefix, group, ancestors)
    if type(entries)~='table' or ancestors[entries] then return end
    ancestors[entries] = true
    local names = {}
    for key in pairs(entries) do
      if type(key) == "string" and key:match("^[%a_][%w_]*$") then names[#names + 1] = key end
    end
    table.sort(names)
    for _, key in ipairs(names) do
      local value = entries[key]
      local qualified = prefix .. "." .. key
      if D.is(value) or type(value) == "function" then
        catalog_values[value]=true
        catalog[#catalog + 1] = { name = qualified, title = key, group = group, sourcePath = source_path(value, group), callable = type(value) == "function",
          exports=require('typeql.namespaces').metadata(registry.project,value) }
      elseif require('typeql.util').is_plain(value) then
        collect(value, qualified, group, ancestors)
      end
    end
    ancestors[entries] = nil
  end
  for _, group in ipairs { "queries", "dimensions", "metrics", "base", "tables", "types" } do
    collect(group=="types" and inspection.builtins() or registry[group], group, group, {})
  end
  local N=require('typeql.namespaces')
  for _,ns in ipairs(N.catalog(registry.project)) do for _,exp in ipairs(ns.exports) do
    local value=N.get(registry.project,ns.name)[exp.name]
    if not catalog_values[value] then
      catalog_values[value]=true
      local definition=type(value)=='function' and exp.definition or inspection.definition(value)
      catalog[#catalog+1]={name=exp.path,title=exp.name,group=ns.name,callable=type(value)=='function',
        sourcePath=relative_path(definition and definition.path),exports=N.metadata(registry.project,value)}
    end
  end end
  return catalog
end

local value = require("typeql.inspection_registry").resolve(registry, name)
local context = inspection.add_registry(inspection.context(registry.project), registry)
local ns=require('typeql.namespaces')
local available={}
for _,entry in ipairs(ns.catalog(registry.project)) do available[#available+1]=ns.get(registry.project,entry.name) end
if #available>0 then
  context.scope={values={registry=registry,imports=ns.use(available)}}
  context.scopeMode='namespace'
end
local member_name = name:match("([^.]+)$")
if args[2] == "--inspect" then
  local part = args[3]
  local component = args[4]
  if (part and part ~= "") or (component and component ~= "") then
    assert(not part or part == "" or part == "result" or part == "domain", "invalid dimension selector")
    assert(D.is(value), "dimension selector expects a dimension or metric")
    local dtype
    if part ~= "domain" then dtype = D.type_of(value)
    else
      local state = D.state(value)
      dtype = assert(state.domain or state.source, "metric has no domain")
      dtype = D.type_of(dtype)
    end
    for index in (component or ""):gmatch("[^.]+") do
      local form = D.display_form(dtype, context.scope)
      local child = form.parts and form.parts[tonumber(index)]
      if not child and D.sets.state(dtype).literal_variants then
        local part = (inspection.literal_parts(dtype) or {})[tonumber(index)]
        if part then child = { dimension = part } end
      end
      assert(child, "dimension component does not exist")
      dtype = child.dimension
    end
    return description(dtype, { name = D.display_type(dtype, context.scope), context = context })
  else
    return description(value, { path = name, name = member_name, context = context })
  end
elseif args[2] == "--document" then
  local request = json.decode(args[3] or "{}")
  assert(type(request) == "table", "configuration must be an object")
  assert(request.filters == nil, "interactive filters are not supported")
  local signature
  if type(value)=="function" then
    signature = inspection.describe(value, { path = name, context = context })
    value = interaction.invoke(registry, value, request.arguments or {})
  else assert(not request.arguments or next(request.arguments) == nil, "dimension does not accept arguments") end
  local document = query_document.document(value, name, { path = name, name = member_name, context = context })
  if signature then signature.typeLabel=document.inspection.typeLabel;signature.types=document.inspection.types end
  document.configuration = { path = name, arguments = request.arguments or json.object(), signature = signature }
  for _, parameter in ipairs(signature and signature.parameters or {}) do
    if document.configuration.arguments[parameter.name] == nil then document.configuration.arguments[parameter.name] = parameter.default end
  end
  document.configuration.code = interaction.code(name, signature, document.configuration.arguments)
  return document
else
  return "/m/"..name
end

end

function M.resolve(registry,selector,request)
  if selector.generation and (selector.reference or selector.component or selector.dimension) then
    require('typeql.relationship_graph').ensure(registry)
    local current=require('typeql.native').request({operation='explorer',method='resource'}).version
    assert(selector.generation==current,'Модель изменилась. Откройте исходное выражение заново для актуальных связей.')
  end
  local value,context,title
  if selector.locator then
    local target=assert(request and request.target,'Missing expression locator')
    target._session=request._session
    local hover=require('typeql.lsp.hover')
    value=assert(hover.target(target),'Выражение недоступно в текущем контексте редактора')
    context=hover.context(target,value)
    title=target.syntax.identifier.name
  else
    title=assert(selector.path,'Выберите объект Explorer')
    value=require('typeql.inspection_registry').resolve(registry,title)
    context=inspection.add_registry(inspection.context(registry.project),registry)
    local ns=require('typeql.namespaces');local available={}
    for _,entry in ipairs(ns.catalog(registry.project)) do available[#available+1]=ns.get(registry.project,entry.name) end
    if #available>0 then context.scope={values={registry=registry,imports=ns.use(available)}};context.scopeMode='namespace' end
  end
  if type(value)=='function' and selector.arguments~=nil then value=interaction.invoke(registry,value,selector.arguments) end
  if selector.reference or selector.member then
    inspection.describe(value,{name=title,path=selector.path,context=context})
    if selector.reference then
      local selected
      for object,id in pairs(context.referenceIds) do if id==selector.reference then selected=object end end
      value=assert(selected,'Связанный объект больше не доступен. Откройте исходное выражение заново.')
    end
    if selector.member then
      local scope=context.scope
      value=D.scope.with(scope,function() return value[selector.member] end)
      assert(value,'Метрика больше не доступна')
      title=selector.member
    end
  end
  if selector.dimension or selector.component then
    assert(D.is(value),'dimension selector expects dimension or metric')
    if selector.dimension=='domain' then local state=D.state(value);value=D.type_of(assert(state.domain or state.source,'metric has no domain'))
    else value=D.type_of(value) end
    for index in (selector.component or ''):gmatch('[^.]+') do
      local form=D.display_form(value,context.scope)
      local child=form.parts and form.parts[tonumber(index)]
      if not child and D.sets.state(value).literal_variants then
        local part=(inspection.literal_parts(value) or {})[tonumber(index)]
        if part then child={dimension=part} end
      end
      assert(child,'dimension component does not exist');value=child.dimension
    end
  end
  return value,context,title
end
function M.inspect(registry,selector,request)
  local base={path=selector.path,locator=selector.locator,arguments=selector.arguments}
  local original,original_context,original_title=M.resolve(registry,base,request)
  local graphDoc=description(original,{path=selector.path,name=selector.path and original_title:match('([^.]+)$') or original_title,context=original_context})
  local doc=graphDoc
  if selector.reference or selector.member or selector.dimension or selector.component then
    local value,context,title=M.resolve(registry,selector,request)
    local type_selection=selector.reference or selector.dimension or selector.component
    local label=type_selection and D.display_type(value,context.scope) or (selector.member or title:match('([^.]+)$'))
    doc=description(value,{name=label,context=context})
    if selector.member then doc.member=selector.member end
    doc.references=graphDoc.references
  end
  if selector.locator and request.target then
    local target=request.target
    local path=paths.source(target.uri)
    original_context.sources[path]=target.source
    doc.usageCode=inspection.source_context({path=path,line=target.position.line+1},original_context,12,4)
  end
  graphDoc.sourceFiles=nil;doc.sourceFiles=nil
  return doc,graphDoc
end
return M
