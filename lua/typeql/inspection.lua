-- One native semantic description for editors, web clients and previews.
local D=require('typeql.dimensions.core')
local S=D.sets
local E=require('typeql.metric')
local json=require('typeql.json')
local presentation=require('typeql.presentation')
local namespaces=require('typeql.namespaces')
local paths=require('typeql.paths')
local M={}
local function keys(t) local r={};for k in pairs(t or {}) do if type(k)=='string' then r[#r+1]=k end end;table.sort(r);return r end
local function state(v) local ok,s=pcall(D.state,v);return ok and s or {} end
local function definition(v)
  if type(v)=='function' then
    local saved=package.loaded['typeql.runtime.definitions']
    saved=saved and saved.function_info(v)
    if saved then return {path=saved.path,line=saved.line} end
    local s=debug.getinfo(v,'S');return {path=s.source:gsub('^@',''),line=s.linedefined}
  end
  if not D.is(v) then return nil end
  require('typeql.runtime.declarations').materialize(v)
  local s=state(v)
  if s.decl then return state(s.decl).definition end
  return s.definition or (S.is(v) and S.state(v).definition) or (s.value and E.state(s.value).definition)
end
M.definition=definition
function M.builtins()
  local out={}
  for name,value in pairs(require('typeql')) do if S.is(value) then out[name]=value end end
  return out
end
function M.context(project,scope)
  local context={project=project,scope=scope,scopeMode=scope and 'editor' or 'declaration',paths={},plans={},dimensions={},sources={},sourceFiles={},exports={},referenceIds={},referenceValues={},referenceable={}}
  local builtins=M.builtins()
  for _,name in ipairs(keys(builtins)) do
    local value=builtins[name]
    if not context.paths[value] then
      context.paths[value]='types.'..name
      context.dimensions[#context.dimensions+1]={value=value,path='types.'..name}
    end
  end
  return context
end
function M.add_registry(context,registry)
  context.registry=registry
  context.registryPaths=context.registryPaths or {}
  context.canonicalTypes=context.canonicalTypes or {}
  local seen={}
  local function visit(v,path)
    if D.is(v) or type(v)=='function' then
      -- Keep every public address, even when the same object was already
      -- registered under its preferred canonical path.
      context.registryPaths[path]=v
      if context.paths[v] then return end
      context.paths[v]=path
      if D.is(v) and state(v).declaration then context.exports[v]={path=path,owner=path} end
      if S.is(v) then
        local dtype=D.type_of(v)
        local key=S.state(dtype).key..'\0'..S.name(v)
        context.canonicalTypes[key]=context.canonicalTypes[key] or v
        if not context.paths[dtype] and S.name(dtype)==S.name(v) then
          context.paths[dtype]=path
        end
        context.dimensions[#context.dimensions+1]={value=v,path=path}
        local raw=state(v).value
        if raw and E.state(raw).plan then context.plans[E.state(raw).plan]={value=raw,path=path} end
        for _,decl in ipairs(state(v).catalog or {}) do
          local entry=state(decl)
          if entry.declaration then
            context.exports[decl]=context.exports[decl] or {path=path..'.'..entry.name,owner=path}
          end
        end
      end
    elseif require('typeql.util').is_plain(v) and not seen[v] then
      seen[v]=true;for _,k in ipairs(keys(v)) do visit(v[k],path..'.'..k) end
      seen[v]=nil
    end
  end
  for _,group in ipairs{'base','dimensions','metrics','tables','queries'} do visit(registry[group],group) end
  for name,value in pairs(M.builtins()) do visit(value,'types.'..name) end
  for _,ns in ipairs(namespaces.catalog(registry.project)) do
    for _,exp in ipairs(ns.exports) do visit(namespaces.get(registry.project,ns.name)[exp.name],exp.path) end
  end
  context.scope=context.scope or {values={registry=registry}}
  return context
end
local function location(d) return d and {path=d.path,line=d.line,column=d.column} or nil end
local function source_context(d,context,before,after)
  if not d or not d.path or not d.line or d.line<1 then return nil end
  local path=paths.source(d.path):gsub('^%./','')
  local text=context.sources[path] or context.sources[d.path]
  if not text then
    local root=paths.normalize(os.getenv('PWD') or '.')..'/'
    local relative=path:sub(1,#root)==root and path:sub(#root+1) or path
    if paths.is_absolute(relative) or relative:find('..',1,true) or not relative:match('%.lua$') then return nil end
    local f=io.open(relative,'r');if not f then return nil end;text=f:read('*a');f:close()
  end
  context.sourceFiles=context.sourceFiles or {};context.sourceFiles[path]=text
  local lines={};for line in (text..'\n'):gmatch('(.-)\n') do lines[#lines+1]=line end
  local first,last=math.max(1,d.line-(before or 3)),math.min(#lines,d.line+(after or 12))
  return {path=path,line=first,focusLine=d.line,code=table.concat(lines,'\n',first,last)}
end
M.source_context=source_context
function M.literal_parts(t)
  local state=S.state(t)
  if not state.literal_variants then return nil end
  if state.tag=='union' then return state.parts end
  local parts={}
  local primitive={string=S.String,number=S.Number,boolean=S.Bool}
  for _,variant in ipairs(state.literal_variants) do
    parts[#parts+1]=S.literal(variant.value,primitive[type(variant.value)])
  end
  return parts
end
local function type_info(t,context,form)
  form=form or D.display_form(t,context.scope)
  -- Keep the canonical declaration for an already named type; an equivalent
  -- row view with the same name need not replace its navigation target.
  if not S.state(t).literal_variants and not (context.paths[t] and form.name==S.name(t)) then t=form.dimension end
  -- Inferred types may be a fresh wrapper of the declared semantic type.
  -- Prefer the first registered declaration for its type key and display name.
  t=(context.canonicalTypes or {})[S.state(t).key..'\0'..form.name] or t
  local result={name=form.name,named=S.state(t).name~=nil,kind=S.state(t).tag,path=context.paths[t],definition=location(definition(t))}
  if result.kind=='literal' then
    result.literal=S.state(t).value
    result.literalBase=context.paths[S.state(t).primitive]
  end
  result.exports=namespaces.metadata(context.project,t)
  if not result.path and not rawequal(t,context.referenceRoot) and context.referenceable[t] and state(t).project then
    if not context.referenceIds[t] then
      context.referenceValues[#context.referenceValues+1]=t
      context.referenceIds[t]='dimension'..#context.referenceValues
    end
    result.reference=context.referenceIds[t]
  end
  if form.parts then
    result.operator=form.tag
    result.fieldNames=form.field_names
    result.parts=json.array()
    for _,part in ipairs(form.parts) do result.parts[#result.parts+1]=type_info(part.dimension,context,part) end
  elseif S.state(t).literal_variants and not (S.state(t).name and form.name==S.state(t).name) then
    -- A named enumeration prints as its dimension name with a link.
    result.operator='union'
    result.parts=json.array()
    for _,part in ipairs(M.literal_parts(t)) do
      result.parts[#result.parts+1]=type_info(part,context,{dimension=part,name=S.name(part)})
    end
  end
  return result
end
M.type_link=type_info
local function function_description(fn,options,context)
  local saved=package.loaded['typeql.runtime.definitions']
  saved=saved and saved.function_info(fn)
  local info=saved and {nparams=#saved.parameters,isvararg=saved.vararg} or debug.getinfo(fn,'Su')
  local metadata=require('typeql.function_metadata')
  local description=metadata.get(fn) or {}
  local parameters=json.array()
  for i=1,info.nparams do
    local name=saved and saved.parameters[i] or debug.getlocal(fn,i) or ('arg'..i)
    local supplied=(description.parameters or {})[name] or {}
    local hasDefault=supplied.default~=nil or supplied.optional==true or metadata.has_fallback(fn,name)
    parameters[#parameters+1]={name=name,kind='value',optional=hasDefault,hasDefault=hasDefault,
      default=supplied.default,description=supplied.description,choices=json.array()}
  end
  local d=definition(fn)
  return {version=1,kind='function',name=options.name or (options.path and options.path:match('[^.]+$')) or 'function',
    path=options.path or context.paths[fn],typeLabel='Lua function',types=json.array(),parameters=parameters,
    argumentStyle='lua',variadic=info.isvararg,definition=location(d),sourceCode=source_context(d,context),
    description=description.description,
    metrics=json.array(),functions=json.array(),commonFunctions=json.array()}
end
function M.describe(value,options)
  options=options or {}
  local context=options.context or M.context(state(value).project,options.scope)
  if type(value)=='function' then
    local doc=function_description(value,options,context)
    doc.exports=namespaces.metadata(context.project,value)
    return doc
  end
  if not options._reference then
    context.referenceIds={};context.referenceValues={};context.referenceable={}
    context.referenceRoot=D.is(value) and D.type_of(value) or nil
    local registered={}
    for _,item in ipairs(context.dimensions) do if item.path then registered[#registered+1]=item end end
    context.dimensions=registered
  end
  local original_scope=options.scope or context.scope or D.scope.capture()
  if not options.scope and context.scopeMode=='declaration' then
    local st=state(value)
    original_scope=D.scope.recorded(st.decl or value) or D.scope.recorded(st.source) or original_scope
  end
  context.scope={};for k,v in pairs(original_scope) do context.scope[k]=v end
  context.scope._display_names={}
  context.scope._display_forms={}
  context.scope._visible_aliases=nil
  local seen={}
  for _,item in ipairs(context.dimensions) do seen[item.value]=true end
  local function visible(v,depth)
    if seen[v] then return end
    seen[v]=true
    if S.is(v) then
      context.referenceable[v]=true
      if state(v).project then context.dimensions[#context.dimensions+1]={value=v} end
    elseif require('typeql.util').is_plain(v) and depth<3 then
      for _,child in pairs(v) do visible(child,depth+1) end
    end
  end
  if not options.detail then
    for _,v in pairs(context.scope.values or {}) do visible(v,0) end
  end
  if D.is_value(value) or rawequal(value,D.null) then
    local dtype=rawequal(value,D.null) and S.Null or D.type_of(value)
    return {version=1,kind='fact',name=options.name or tostring(value),path=options.path,
      typeLabel=D.display_type(dtype,context.scope),types=json.array{type_info(dtype,context)},
      description=rawequal(value,D.unit) and 'unit — единственный ненулевой факт множества Unit.' or nil,
      nullable=rawequal(value,D.null),metrics=json.array(),functions=json.array(),commonFunctions=json.array()}
  end
  assert(D.is(value),'inspection expects a dimension, metric, fact or Lua function')
  local interface_ok,interface=pcall(function() return value:interface(context.scope,{semantic=true,all_namespaces=context.scopeMode=='namespace'}) end)
  local roots,keys_seen,type_keys,dimensions,expressions,expression_seen={},{},json.array(),json.array(),json.array(),{}
  local ast=require('typeql.ast')
  local function remember(t)
    if not t then return end
    local node=S.state(t)
    if keys_seen[node.key] then return end
    keys_seen[node.key]=true;roots[#roots+1]=t;type_keys[#type_keys+1]=node.key
    for _,name in ipairs{'parent','left','right','primitive'} do if S.is(node[name]) then remember(node[name]) end end
    for _,part in ipairs(node.parts or {}) do remember(part) end
    for _,field in ipairs(node.fields or {}) do remember(field.type) end
  end
  local function collect(v)
    local st=state(v);remember(D.type_of(v))
    local domain=st.domain or st.source
    if domain and D.is(domain) then remember(D.type_of(domain)) end
    local raw=st.value
    if raw then
      local rs=E.state(raw);local expression=rs.formula or rs.expression
      if expression then local id=ast.id(expression);if not expression_seen[id] then expression_seen[id]=true;expressions[#expressions+1]=id end end
    end
  end
  collect(value)
  if interface_ok then for _,entry in ipairs(interface.metrics) do if not entry.error then collect(entry.metric) end end end
  local form_keys=json.array();for i,key in ipairs(type_keys) do form_keys[i]=key end
  for i,item in ipairs(context.dimensions) do
    local t=D.type_of(item.value);remember(t)
    if not rawequal(item.value,value) then dimensions[#dimensions+1]={id=i,type=S.state(t).key} end
  end
  local inputs,aliases=D.presentation_inputs(context.scope,roots)
  for _,t in ipairs(roots) do inputs.types[#inputs.types+1]=t end
  inputs.type_keys=form_keys;inputs.dimensions=dimensions;inputs.expressions=expressions
  inputs.labels=require('typeql.inspection_expression').labels(context)
  local semantics=S.request('description',D.type_of(value),nil,inputs)
  for key,form in pairs(semantics.forms) do
    context.scope._display_forms[key]=D.decode_display(form,aliases,semantics)
    context.scope._display_names[key]=form.name
  end
  context._engine_inspection_formulas=semantics.formulas
  local function describe(v,name,path,depth)
    local st=state(v)
    local decl=st.decl and state(st.decl) or st
    local dtype=D.type_of(v)
    local def=definition(v)
    local raw=st.value
    local doc={version=1,kind=S.is(v) and 'dimension' or 'metric',name=name or decl.name or S.name(dtype),path=path,
      typeLabel=D.display_type(dtype,context.scope),types=json.array{type_info(dtype,context)},definition=location(def),
      description=decl.doc or (S.is(v) and S.state(v).description) or (raw and E.state(raw).doc),sourceCode=source_context(def,context),
      metrics=json.array(),functions=json.array(),commonFunctions=json.array(),alternatives=json.array(),
      related={same=json.array(),broader=json.array(),narrower=json.array(),overlapping=json.array()},
      nullable=semantics.nullable[S.state(dtype).key],invertible=decl.inverse==true}
    if doc.types[1].operator=='union' then doc.types=doc.types[1].parts end
    local domain=decl.domain or st.source
    doc.exports=namespaces.metadata(context.project,st.decl or v)
    doc.semanticId=namespaces.semantic_id(st.decl or v)
    doc.identityReference=D.is_identity_reference(st.decl or v) or nil
    if depth==0 then doc.nameAliases=namespaces.aliases(st.decl or v,context.scope) end
    local group_source=raw and (E.state(raw).plan or E.state(raw).source)
    local branches,grouped
    if raw then branches,grouped=D.group_info(group_source) end
    if branches then
      doc.grouping={branches=json.array()}
      for _,branch in ipairs(branches) do
        doc.grouping.branches[#doc.grouping.branches+1]={type=type_info(branch.type,context),flags=branch.flags}
      end
    end
    if grouped or domain then
      doc.source=type_info(grouped or D.type_of(domain),context);doc.domain=doc.source
    end
    local node=S.state(dtype)
    if node.literal_variants then
      doc.literalVariants=json.array()
      for _,variant in ipairs(node.literal_variants) do
        local fields=json.object()
        for key,attribute in pairs(variant.fields) do fields[key]=attribute end
        doc.literalVariants[#doc.literalVariants+1]={value=variant.value,fields=fields}
      end
    end
    if node.tag=='union' and #doc.types>1 then for _,part in ipairs(doc.types) do doc.alternatives[#doc.alternatives+1]=part end end
    if node.tag=='product' then
      doc.components={}
      for _,field in ipairs(S.components(dtype)) do doc.components[field.name]=type_info(field.type,context) end
    end
    if raw then
        local rs=E.state(raw)
        local ok,formula=pcall(require('typeql.inspection_expression'),rs.formula or rs.expression,context)
        if ok then doc.formula=formula end
    end
    if depth==0 then
      if interface_ok then
        for _,entry in ipairs(interface.metrics) do
          local child=entry.error and {version=1,name=entry.name,kind='metric',typeLabel='Ambiguous',types=json.array(),metrics=json.array(),functions=json.array(),commonFunctions=json.array()}
            or describe(entry.metric,entry.name,path and path..'.'..entry.name,depth+1)
          child.member=entry.name;child.description=entry.description or child.description
          -- Owner-qualified alternatives describe distinct exported metrics.
          -- Navigate to that owner, including when the current type has no
          -- scalar identity on which to lower the partial application.
          if entry.export_path and entry.name:match('^[%w_]+%.[%w_]+%.') then child.path=entry.export_path end
          child.origin=entry.origin;child.projection=json.array(entry.projection or {});child.applicability=entry.rank==1 and 'full' or entry.rank==2 and 'partial' or 'ambiguous'
          child.groupKey=entry.group_key==true or (D.is_expr(entry.metric) and E.is_group_key(D.unwrap(entry.metric))) or false
          child.error=entry.error
          child.namespace=entry.namespace
          if entry.name_aliases then
            child.nameAliases=json.array()
            for _,alias in ipairs(entry.name_aliases) do
              child.nameAliases[#child.nameAliases+1]={name=alias.name,namespace=alias.namespace,path=alias.path,definition=location(alias.definition)}
            end
          end
          if entry.semantic_id then child.semanticId=entry.semantic_id end
          if entry.definition then child.definition=location(entry.definition) end
          doc.metrics[#doc.metrics+1]=child
        end
        for _,group in ipairs{{'functions','functions'},{'common_functions','commonFunctions'}} do
          for _,entry in ipairs(interface[group[1]] or {}) do doc[group[2]][#doc[group[2]]+1]={name=entry.name,kind=entry.kind or 'function',capability=entry.capability,description=entry.description} end
        end
      else doc.interfaceError=tostring(interface) end
      for _,row in ipairs(semantics.related) do
        local item=context.dimensions[row.id]
        local related=type_info(item.value,context)
        related.name=S.name(item.value);related.path=item.path or related.path;related.metrics=json.array()
        related.definition=location(definition(item.value));related.access=row.access
        doc.related[row.relation][#doc.related[row.relation]+1]=related
      end
    end
    return doc
  end
  local doc=describe(value,options.name,options.path or context.paths[value],0)
  if not options.detail then
    doc.namespaces=namespaces.catalog(context.project)
    require('typeql.inspection_graph').enrich(doc,value,context,type_info,definition)
  end
  if not options.detail and not options._reference and #context.referenceValues>0 then
    doc.references=json.object()
    local index=1
    while index<=#context.referenceValues and index<=32 do
      local other=context.referenceValues[index]
      doc.references[context.referenceIds[other]]=M.describe(other,{context=context,scope=context.scope,_reference=true})
      index=index+1
    end
    doc.referencesTruncated=#context.referenceValues>32
    local function prune(v)
      if type(v)~='table' then return end
      local reference=rawget(v,'reference')
      if reference and not doc.references[reference] then v.reference=nil end
      for _,child in pairs(v) do prune(child) end
    end
    prune(doc)
  end
  if not options._reference then doc.sourceFiles=context.sourceFiles end
  return doc
end
function M.type_markdown(document)
  local out={}
  for _,t in ipairs(document.types or {}) do out[#out+1]=presentation.reference_markdown(t.name,t.definition) end
  return #out>0 and table.concat(out,' | ') or '`'..document.typeLabel..'`'
end
-- Each metadata operation sees fresh source snapshots; nested reads share them.
local describe=M.describe
function M.describe(...) return require('typeql.ast').read_sources(describe,...) end
return M
