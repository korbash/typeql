local json=require('typeql.json')
local paths=require('typeql.paths')
local evaluator=require('typeql.lsp.evaluator')
local D=require('typeql.dimensions.core')
local inspection=require('typeql.inspection')
local presentation=require('typeql.presentation')
local M={}
local function known(v) return D.is(v) or D.is_value(v) or rawequal(v,D.null) or type(v)=='function' end
local function evaluate(request,expressions,options)
  local values,failure=evaluator.evaluate(request,expressions,options)
  if failure then request._failure=failure end
  return values
end
function M.target(request)
  local s=request.syntax
  local receiver=type(s.receiver)=='string' and s.receiver or nil
  local runtime=type(s.runtime_expression)=='string' and s.runtime_expression or nil
  local expression=type(s.expression)=='string' and s.expression or s.identifier.name
  if s.role=='method' then
    local mutation=({from=true,metrics=true,dimension=true,metric=true,table=true,values=true,derive=true,materialized_as=true,export=true,namespace=true,import_namespaces=true,describe_namespaces=true})[s.identifier.name]
    if runtime then
      local values=evaluate(request,{runtime},{prefer_runtime=true,runtime_expressions={runtime}})
      if values and known(values[1]) then return values[1] end
    end
    if mutation and receiver then
      local values=evaluate(request,{receiver},{prefer_runtime=true})
      if values and D.is(values[1]) then request._method=s.identifier.name;return values[1] end
      if values then
        local method=values[1][s.identifier.name]
        if type(method)=='function' then return method end
      end
      return nil
    end
    if type(s.call)=='string' then
      local values=evaluate(request,{s.call})
      if values and known(values[1]) then return values[1] end
    end
    if receiver then
      local values=evaluate(request,{receiver})
      if values then
        local ok,value=pcall(function() return values[1][s.identifier.name] end)
        if ok and known(value) then return value end
      end
    end
  elseif s.role=='metric_field' then
    local expressions=receiver and {receiver} or type(s.call)=='string' and {s.call}
    if expressions then
      local values=evaluate(request,expressions,{prefer_runtime=true})
      if values and D.is(values[1]) then
        local ok,value=pcall(function() return D.scope.with(request._dimension_context or D.scope.capture(),function() return values[1][s.identifier.name] end) end)
        if ok and known(value) then return value end
      end
    end
  else
    local values=evaluate(request,{expression},runtime and {prefer_runtime=true,runtime_expressions={runtime}} or nil)
    if values and known(values[1]) then return values[1] end
  end
end
function M.context(request,value)
  local session=require('typeql.lsp.session').for_request(request)
  local ok,state=pcall(D.state,value)
  local context=inspection.context(ok and state.project or nil,request._dimension_context)
  -- A hover does not render the project catalogue or exploration graph.
  -- Paths are resolved from persisted bindings for the requested objects.
  local definitions=require('typeql.runtime.definitions')
  setmetatable(context.paths,{__index=function(_,object) return definitions.address(object) end})
  return context
end
function M.markdown(value,request)
  local context=M.context(request,value)
  local identifier=request.syntax and request.syntax.identifier
  local name=identifier and identifier.name
  if request._method or request.syntax.role=='method' or not (name and name:match('^[%a_][%w_]*$')) then name=nil end
  local doc=inspection.describe(value,{name=name,context=context,scope=request._dimension_context,detail='hover'})
  if request.uri and request.source and request.position then
    local path=paths.source(request.uri)
    context.sources[path]=request.source
    doc.usageCode=inspection.source_context({path=path,line=request.position.line+1},context,12,4)
  end
  doc.sourceFiles=context.sourceFiles
  request._document=doc
  local lines={'**'..doc.kind..':** '..inspection.type_markdown(doc)}
  if doc.domain then lines[#lines+1]='\n**Domain:** '..presentation.reference_markdown(doc.domain.name,doc.domain.definition)..' → '..inspection.type_markdown(doc) end
  if doc.definition then lines[#lines+1]='\nDeclared at '..presentation.reference_markdown(doc.name,doc.definition) end
  if doc.description then lines[#lines+1]='\n'..doc.description end
  local aliases=doc.nameAliases or doc.exports
  if aliases and #aliases>0 then
    lines[#lines+1]='\n**Имена в неймспейсах:**'
    for _,alias in ipairs(aliases) do lines[#lines+1]='- `'..alias.namespace..'.'..alias.name..'`' end
  end
  if doc.kind=='function' then
    local args={};for _,p in ipairs(doc.parameters) do if not p.hasDefault then args[#args+1]=p.name end end
    if doc.variadic then args[#args+1]='...' end
    lines[#lines+1]='\n```lua\n'..doc.name..'('..table.concat(args,', ')..')\n```'
  end
  if request._method then lines[#lines+1]='\n`:'..request._method..'(...)`' end
  if doc.invertible then lines[#lines+1]='\nInvertible on its image.' end
  if doc.components then
    local names,parts={},{}
    for name in pairs(doc.components) do names[#names+1]=name end
    table.sort(names)
    for _,name in ipairs(names) do parts[#parts+1]='`.'..name..'`: '..doc.components[name].name end
    lines[#lines+1]='\n**Projections:** '..table.concat(parts,'; ')
  end
  if #doc.metrics>0 then
    lines[#lines+1]='\n**Metrics**'
    for _,entry in ipairs(doc.metrics) do
      local extra=entry.error and (' — '..entry.error) or ' — '..entry.applicability
      if entry.origin then extra=extra..' · '..entry.origin end
      if #entry.projection>0 then extra=extra..' · .'..table.concat(entry.projection,'.') end
      lines[#lines+1]='- '..presentation.reference_markdown(entry.name,entry.definition)..': '..inspection.type_markdown(entry)..extra
    end
  end
  for _,group in ipairs{{'functions','Functions'},{'commonFunctions','Common functions'}} do
    if #doc[group[1]]>0 then
      local names={};for _,f in ipairs(doc[group[1]]) do names[#names+1]='`'..f.name..'()`' end
      lines[#lines+1]='\n**'..group[2]..'**\n'..table.concat(names,', ')
    end
  end
  if doc.formula and doc.kind=='metric' then lines[#lines+1]='\n**Expression**\n```lua\n'..doc.formula.code..'\n```' end
  if not request._no_preview and request.locator then
    local encoded=json.encode(request.locator):gsub('.',function(c) return string.format('%02x',string.byte(c)) end)
    local base=request._explorer and request._explorer.url or os.getenv('TYPEQL_EXPLORER_URL') or 'http://localhost:4310'
    local url=base:gsub('/$','')..'/e/'..encoded
    local access=request._explorer and request._explorer.access_token or os.getenv('TYPEQL_EXPLORER_TOKEN');local fragment=access and '#typeql-token='..access or ''
    lines[#lines+1]='\n[Исследовать dimension или метрику в вебе ↗]('..url..'?inspect=1'..fragment..')'
    lines[#lines+1]='\n[Открыть SQL и результат ↗]('..url..fragment..')'
  end
  if doc.interfaceError then lines[#lines+1]='\n**Resolution error**\n```text\n'..doc.interfaceError..'\n```' end
  return table.concat(lines,'\n')
end
function M.evaluate(request)
  local value=M.target(request)
  if not value then
    local failure=request._failure and tostring(request._failure)
    if failure and (failure:find('ambiguous',1,true) or failure:find('no metric',1,true)) then
      return {contents={kind='markdown',value='**TypeQL error**\n\n```text\n'..failure..'\n```'},range=request.syntax.identifier.range}
    end
    if request._failure then error(request._failure,0) end
    return json.null
  end
  request._value=value
  return {contents={kind='markdown',value=M.markdown(value,request)},range=request.syntax.identifier.range}
end
return M
