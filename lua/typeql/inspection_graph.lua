-- Bounded, serializable exploration of the same sets and declarations used by
-- the resolver. Discovery never adds candidates to the active lexical scope.
local D=require('typeql.dimensions.core')
local S=D.sets
local E=require('typeql.metric')
local J=require('typeql.json')
local M={}
local function state(v) local ok,s=pcall(D.state,v);return ok and s or {} end
local function path(p)
  if not p then return nil end
  p=p:gsub('^%./','')
  local root=(os.getenv('PWD') or '.')..'/'
  return p:sub(1,#root)==root and p:sub(#root+1) or p
end
function M.enrich(doc,value,ctx,link,definition)
  local raw=state(value).value
  local dtype=D.type_of(value)
  local packet,preferred=S.prepare('graph_nodes',nil,nil,{types={dtype}})
  packet.operation='explorer';packet.method='provenance';packet.type=S.state(dtype).key
  packet.metric=raw and E.state(raw).native_id
  packet.labels=require('typeql.inspection_expression').labels(ctx)
  local provenance=require('typeql.native').request(packet)
  provenance=S.decode({value=provenance,nodes=J.array()},preferred)
  local function decorate(node)
    local t=assert(S.from_key(node.type,provenance),'missing inspection type')
    ctx.referenceable[t]=true
    node.dimension=link(t,ctx);node.type=nil
    for _,child in ipairs(node.children) do decorate(child) end
  end
  decorate(provenance.structure)
  doc.structure=provenance.structure
  if provenance.construction~=J.null then doc.construction=provenance.construction end

  local scope={};for k,v in pairs(ctx.scope) do scope[k]=v end
  scope.values={};for k,v in pairs(ctx.scope.values or {}) do scope.values[k]=v end
  scope.values.__receiver=value
  local candidates=D.scope.candidates(scope)
  local visible={};for _,c in ipairs(candidates) do visible[c.value]=c end
  local groups={local_={key='local',title='Текущая область',metrics=J.array()},outer={key='outer',title='Внешние области',metrics=J.array()},
    import={key='import',title='Импортированные объявления',metrics=J.array()},available={key='available',title='Можно подключить',metrics=J.array()}}
  local selected,selected_formulas={},{}
  for _,entry in ipairs(doc.metrics) do
    selected[entry.name]=entry
    if entry.semanticId and not entry.error then
      local projection=table.concat(entry.projection or {},'.')
      selected_formulas[entry.semanticId..'\0'..projection]=entry
      if projection~='' then selected_formulas[entry.semanticId..'|projection='..projection..'\0'..projection]=entry end
    end
  end
  local inventory={};for v,c in pairs(visible) do inventory[v]=c end
  for v in pairs(ctx.exports) do inventory[v]=inventory[v] or {value=v,origin='available',rank=0} end
  local dtype=D.type_of(value)
  local declarations,handles,values=J.array(),{},{}
  local N=require('typeql.namespaces')
  for decl,candidate in pairs(inventory) do
    local st=state(decl)
    if st.declaration then
      local id=#handles+1;handles[id]={decl=decl,candidate=candidate}
      local domain=D.type_of(st.domain)
      values[#values+1]=domain;values[#values+1]=st.type
      declarations[#declarations+1]={id=id,name=st.name,domain=S.state(domain).key,result=S.state(st.type).key,
        visibility=D.declaration_visibility(decl,value),visible=visible[decl]~=nil,rank=candidate.rank,export_path=ctx.exports[decl] and ctx.exports[decl].path,
        semantic_id=N.semantic_id(decl)}
    end
  end
  local selections=J.array()
  for _,entry in ipairs(doc.metrics) do selections[#selections+1]={name=entry.name,error=entry.error~=nil,
    semantic_id=entry.semanticId,projection=J.array(entry.projection),applicability=entry.applicability} end
  local rows=S.request('inspection',dtype,nil,{types=values,declarations=declarations,selected=selections})
  for _,row in ipairs(rows) do
    local handle=handles[row.id];local decl,candidate=handle.decl,handle.candidate
    local st=state(decl);local exported=ctx.exports[decl];local d=definition(decl)
    local origin=candidate.origin or 'outer'
    if origin~='available' and path(d and d.path)==path(scope.path) then
      origin=(candidate.origin=='local' or d.scope and scope.scope and d.scope.id==scope.scope.id) and 'local' or 'outer'
    end
    if row.status=='selected' and row.selected_name~=J.null then selected[row.selected_name].origin=origin end
    local key=origin=='local' and 'local_' or groups[origin] and origin or 'outer'
    groups[key].metrics[#groups[key].metrics+1]={name=st.name,path=exported and exported.path,
      definition=d and {path=d.path,line=d.line},exports=N.metadata(ctx.project,decl),semanticId=row.semantic_id,
      domain=link(assert(S.from_key(row.domain,rows),"missing domain "..tostring(row.domain)),ctx),result=link(assert(S.from_key(row.result,rows),"missing result "..tostring(row.result)),ctx),relation=row.relation,
      applicability=row.full and 'full' or 'partial',status=row.status,origin=origin,priority=candidate.rank,
      projection=row.path,description=st.doc,distance=D.scope.distance(scope,d),
      reason=row.status=='shadowed' and (row.full_shadow and 'Есть полностью применимое объявление.' or 'Другое объявление выигрывает по специфичности области или лексическому приоритету.') or nil,
      export=exported and {path=exported.owner,module=path(d and d.path) and path(d.path):match('lua/(.*)%.lua$') and path(d.path):match('lua/(.*)%.lua$'):gsub('/init$',''):gsub('/','.')},
      scope=d and {path=d.path,line=d.line,first=d.scope and d.scope.start_line,last=d.scope and d.scope.end_line}}
  end
  doc.scope={mode=ctx.scopeMode,path=scope.path,line=scope.line,coverage='project-exports'}
  doc.scopeGroups=J.array()
  for _,key in ipairs{'local_','outer','import','available'} do
    local group=groups[key]
    if #group.metrics>0 then doc.scopeGroups[#doc.scopeGroups+1]=group end
  end
  for _,list in pairs(doc.related) do
    for _,entry in ipairs(list) do
      for _,item in ipairs(ctx.dimensions) do if (item.path and item.path==entry.path) or (entry.reference and ctx.referenceIds[item.value]==entry.reference) then
        entry.description=S.state(item.value).description
        for _,decl in ipairs(state(item.value).catalog or {}) do
          local st=state(decl)
          if st.declaration and item.path then entry.metrics[#entry.metrics+1]={name=st.name,path=item.path..'.'..st.name} end
        end
        break
      end end
    end
  end
  local dimensions,targets,entries=J.array(),J.array(),{}
  for _,item in ipairs(ctx.dimensions) do
    local t=D.type_of(item.value);values[#values+1]=t
    dimensions[#dimensions+1]={type=S.state(t).key}
  end
  for _,key in ipairs{'broader','narrower'} do
    for _,entry in ipairs(doc.related[key]) do
      for _,item in ipairs(ctx.dimensions) do
        if (item.path and item.path==entry.path) or (entry.reference and ctx.referenceIds[item.value]==entry.reference) then
          local id=#entries+1;entries[id]=entry
          targets[#targets+1]={id=id,type=S.state(D.type_of(item.value)).key,relation=key}
          break
        end
      end
    end
  end
  for _,row in ipairs(S.request('nearest',dtype,nil,{types=values,dimensions=dimensions,targets=targets})) do
    entries[row.id].nearest=row.nearest
  end
end
return M
