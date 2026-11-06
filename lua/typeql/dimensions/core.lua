-- Lua syntax and scope adapters. Declarations and plans share dimension handles.
local sets = require('typeql.dimensions.set')
local scope = require('typeql.dimensions.scope')
local engine = require('typeql.metric')
local types = require('typeql.types')
local refs = require('typeql.model_reference')
local semantics = require('typeql.contract')
local fields = require('typeql.fields')
local temporal = require('typeql.dimensions.temporal')
local M = {sets=sets,scope=scope}
local scalar_literals=sets.union(sets.union(sets.String,sets.Number),sets.union(sets.Bool,sets.Null))
local builtin_types,builtin_keys
local function builtin_inputs()
  if not builtin_types then
    builtin_types,builtin_keys={},{}
    for name,t in pairs(sets) do if sets.is(t) then builtin_types[#builtin_types+1]=t;builtin_keys[name]=sets.state(t).key end end
  end
  return builtin_types,builtin_keys
end

local ds=setmetatable({}, {__mode='k'})
local es=setmetatable({}, {__mode='k',__index=function(_,value) return engine.syntax(value) end,
  __newindex=function(_,value,state) engine.attach_syntax(value,state) end})
local facts=setmetatable({}, {__mode='k'})
local projects=setmetatable({}, {__mode='k'})
local sources_by_plan=setmetatable({}, {__mode='k'})
local expr_mt, decl_mt={},{}
local serial=0
M.null=setmetatable({}, {__tostring=function() return 'null' end,__newindex=function() error('null is immutable') end})
function M.is_value(x) return type(x)=='table' and facts[x]~=nil end
function M.fact_state(x) return facts[x] end
function M.is_expr(x) return type(x)=='table' and es[x]~=nil end
function M.state(x) return assert(es[x] or ds[x],'expected a dimension or metric') end
function M.stored_owner(x) return ds[x] end
function M.symbol_dimension(value,state)
  ds[value]=setmetatable(state,{__index=function(_,key)
    if key=='value' then require('typeql.runtime.declarations').materialize(value);return ds[value].value end
  end})
end
function M.symbol_declaration(state)
  local value=setmetatable({},decl_mt)
  rawset(es,value,setmetatable(state,{__index=function(_,key)
    if key=='value' or key=='type' or key=='internal' then require('typeql.runtime.declarations').materialize(value);return es[value][key] end
  end}))
  local ps=M.project_state(state.project)
  ps.declarations[#ps.declarations+1]=value
  ps.handles=ps.handles or {};ps.handles[state.native_id]=value;ps.symbolic=true
  scope.register(value,{kind='metric',name=state.name,domain=state.domain,definition=state.definition})
  return value
end
function M.symbol_expression(project,ref)
  local value=setmetatable({},expr_mt)
  local state=setmetatable({project=project},{__index=function(_,key)
    if key~='value' and key~='type' and key~='native_id' and key~='internal' and key~='domain' and key~='source' and key~='decl' and key~='projection' and key~='identity_owner' and key~='component' then return nil end
    require('typeql.runtime.declarations').materialize(value)
    local loaded=es[value] or ds[value]
    return loaded[key]
  end})
  rawset(es,value,state);engine.symbol(value,project,state)
  return value
end
function M.resolve_project(project,id)
  if projects[project] then projects[project].id=id end
end
function M.failed_expression(project,definition,message,recorded)
  local value=recorded or setmetatable({},expr_mt)
  local state=setmetatable({project=project,definition=definition},{__index=function(_,key)
    if key=='type' or key=='value' or key=='native_id' then error(message,2) end
  end})
  rawset(es,value,state);engine.symbol(value,project,state,message)
  return value
end
function M.restore_owner(value,state,id)
  rawset(es,value,nil);engine.detach(value)
  ds[value]=state
  if state.value then
    local plan=engine.state(state.value).plan
    if plan then
      sources_by_plan[plan]=value
      if id then require('typeql.ast').restore_target(value,plan) else require('typeql.ast').register_plan(plan,value) end
      if plan.tag=='model' and not state.view then refs.restore(state.value,state.type or value) end
    end
  end
  if state.project then
    local ps=M.project_state(state.project)
    ps.by_key[sets.state(value).key]=value
  end
  if sets.state(value).definition then scope.restore(value,{kind='dimension',dimension=value,name=sets.name(value),definition=sets.state(value).definition}) end
end
function M.restore_expression(state,recorded)
  if recorded then
    local pending=rawget(es,recorded)
    if pending and pending.declaration then
      state.domain=rawget(pending,'domain') or state.domain;state.source=rawget(pending,'source') or state.source;state.implementation=rawget(pending,'implementation')
      state.definition=rawget(pending,'definition') or state.definition;state.doc=rawget(pending,'doc') or state.doc
      state.type=rawget(pending,'type') or state.type
    end
    rawset(es,recorded,nil);engine.attach_syntax(recorded,state)
    if state.native_id then M.project_state(state.project).handles[state.native_id]=recorded end
    return recorded
  end
  if state.declaration then
    local handles=M.project_state(state.project).handles
    local existing=handles and rawget(handles,state.native_id)
    if existing then
      if rawget(es,existing) then rawset(es,existing,nil);engine.attach_syntax(existing,state) end
      return existing
    end
  end
  local value=setmetatable({},state.declaration and decl_mt or expr_mt)
  es[value]=state
  if state.declaration then
    local ps=M.project_state(state.project)
    ps.handles=ps.handles or {};ps.handles[state.native_id]=value
    scope.restore(value,{kind='metric',name=state.name,domain=state.domain,definition=state.definition})
  end
  return value
end
function M.is_group_result(x) return ds[x] and ds[x].group_result==true or false end
function M.is(x) return sets.is(x) or M.is_expr(x) end
function M.project_state(p)
  local state=require('typeql.project').state(p)
  if projects[p] and projects[p].state~=state then projects[p]=nil end
  projects[p]=projects[p] or {state=state,id=state.native_id,declarations={},pending={},dimensions={},by_key={},revision=0}
  return projects[p]
end
local function record_declaration(p,decl)
  local ps=M.project_state(p)
  if ps.append_declaration then ps.append_declaration(decl)
  else ps.declarations[#ps.declarations+1]=decl end
end
local backing,wrap,apply,resolve,member
local project_receiver
local function nonnull(t) return sets.nonnull(t) end

local function nullable(t) return not sets.disjoint(t,sets.Null) end
local function unview(t) return ds[t] and ds[t].type or t end
function M.type_of(x)
  if facts[x] then return facts[x].type end
  if not sets.is(x) and not es[x] then
    if rawequal(x,M.null) then return sets.Null end
    return sets.literal(x,types.for_literal(x))
  end
  return sets.is(x) and unview(x) or assert(es[x],'expected metric').type
end
function M.unwrap(x)
  if facts[x] then
    local f=facts[x]
    if temporal.info(f.type) and temporal.info(f.type).kind=='instant' then
      return engine.scalar_call(engine.literal(nil,f.value),'to_timestamp',types.datetime)
    end
    return engine.literal(nil,f.value,nil,f.type)
  end
  if sets.is(x) then return backing(x) end
  if es[x] then return es[x].value end
  if rawequal(x,M.null) then return nil end
  return x
end
-- Values have no row domain until a declaration or a peer supplies one.
function M.expression(value, anchor)
  if M.is(value) and (not anchor or engine.compatible_source(M.unwrap(value),M.unwrap(anchor))) then return value end
  local raw=M.unwrap(value)
  if not engine.is_metric(raw) then raw=engine.literal(nil,raw) end
  if anchor then raw=engine.anchor(raw,M.unwrap(anchor)) end
  return wrap(raw,engine.state(raw).returns,anchor and M.source_of(anchor) or M.source_of(value))
end
local function expressions(values)
  local anchor
  for i=1,values.n or #values do
    values[i]=M.expression(values[i])
    if engine.state(M.unwrap(values[i])).source.tag~='unit' then anchor=anchor or values[i] end
  end
  if anchor then
    for i=1,values.n or #values do
      local raw=M.unwrap(values[i])
      assert(engine.state(raw).source.tag=='unit' or engine.compatible_source(raw,M.unwrap(anchor)),
        'components must have the same source')
      values[i]=M.expression(values[i],anchor)
    end
  end
  return values
end
-- A grouping's semantic domain depends only on its keys. Its populated rows
-- and null-key filtering belong to execution, not to set identity.
local function grouping(source)
  local builtin_types,builtins=builtin_inputs()
  local semantics,preferred=sets.prepare('scalar_result',sets.Unit,nil,{types=builtin_types,builtins=builtins})
  local result=require('typeql.native').request{operation='grouping',source=source and require('typeql.ast').describe_source(source),semantics=semantics}
  local branches=sets.decode(result.branches,preferred)
  local domain=sets.decode(result.domain,preferred)
  if branches==require('typeql.json').null then return nil end
  for _,branch in ipairs(branches) do
    branch.type=sets.from_key(branch.type)
    for i,key in ipairs(branch.keys) do branch.keys[i]=sets.from_key(key) end
  end
  return branches,sets.from_key(domain.type)
end
M.group_info=grouping
function M.group_branches(source) local branches=grouping(source);return branches end
function M.group_domain(source) local _,domain=grouping(source);return domain end
function M.declaration_visibility(decl,receiver)
  local s=es[decl];local view=ds[receiver]
  local owner=view or (es[receiver] and ds[es[receiver].source])
  return {name=s and s.name,imported=view and view.imported_fields,masked=view and view.masked_fields,
    result_local=s and s.result_local==true,catalog_members=owner and owner.catalog_members and owner.catalog_members[decl]==true}
end
function M.declaration_visible_on(decl,receiver)
  local request=M.declaration_visibility(decl,receiver)
  request.operation='metrics';request.method='visible'
  return require('typeql.native').request(request)
end
-- A global semantic matrix has no lexical precedence. The API intersects its
-- declaration identities with the actual Lua scope without merging names.
function M.declaration_changed(decl)
  local st=es[decl]
  local ps=M.project_state(st.project)
  if not st.native_id then
    local definition=st.definition or {}
    st.native_id=require('typeql.native').identity('declaration',{project=ps.id,name=st.name,
      domain=sets.state(M.type_of(st.domain)).key,module=definition.path,
      interface=st.result_local and engine.state(st.value).native_id or nil})
  end
  st.graph_revision=(st.graph_revision or 0)+1
  ps.pending[decl]=true;ps.revision=ps.revision+1
  local N=package.loaded['typeql.namespaces'];if N then N.model_changed(st.project,decl) end
end
function M.sync_declarations(project)
  local json=require('typeql.json')
  local ps=M.project_state(project)
  if ps.symbolic then
    local R=require('typeql.runtime.declarations')
    R.materialize(project)
  end
  local changes,types=json.array(),{}
  ps.handles=ps.handles or {}
  for decl in pairs(ps.pending) do
    local st=es[decl]
    ps.handles[st.native_id]=decl
    local domain=M.type_of(st.domain)
    local root=backing(st.domain)
    local raw=engine.state(root);local plans=json.array()
    if raw.plan then plans[1]={id=raw.plan.id,tag=raw.plan.tag,identity=raw.plan.identity} end
    local definition=st.definition and {path=st.definition.path,line=st.definition.line}
    changes[#changes+1]={id=st.native_id,project=ps.id,name=st.name,definition=definition,doc=st.doc,domain=sets.state(domain).key,result=sets.state(st.type).key,identity=st.identity==true,
      application={value=engine.state(st.value).native_id,domain=raw.native_id,internal=st.internal,
        formula=st.formula~=nil and st.formula~=false,identity=st.identity==true,
        source_type=require('typeql.ast').source(refs.type_of(root) or domain),graph={version=1,arena=true,plans=plans,source={tag='unit'}}}}
    types[#types+1]=domain;types[#types+1]=st.type
  end
  if #changes>0 then
    -- Publish the type nodes and declarations as a single catalog update.
    local request=sets.prepare('matrix',nil,nil,{types=types})
    require('typeql.native').request{operation='catalog',method='register',declarations=changes,nodes=request.nodes}
    ps.pending={}
  end
  return ps
end
function M.matrix(receiver,context,options)
  options=options or {};context=context or scope.capture()
  local own=ds[receiver] or es[receiver]
  local project=assert(own and own.project,'matrix requires a project')
  local ps=M.sync_declarations(project)
  local result=sets.request('matrix',M.type_of(receiver),nil,{project=ps.id})
  local visible={}
  if not options.global then
    local captured={};for k,v in pairs(context) do captured[k]=v end
    captured.values={};for k,v in pairs(context.values or {}) do captured.values[k]=v end
    captured.values.__receiver=receiver
    for _,entry in ipairs(scope.candidates(captured)) do visible[entry.value]=true end
  end
  local out={}
  for _,entry in ipairs(result) do
    local declaration=ps.handles[entry.id] or entry._record and require('typeql.runtime.declarations').record(entry._record)
    entry._record=nil
    if options.global or visible[declaration] and M.declaration_visible_on(declaration,receiver) then
      entry.declaration=declaration;entry.result=sets.from_key(entry.result,result)
      for _,projection in ipairs(entry.projections) do
        projection.result=sets.from_key(projection.result,result);projection.domain=sets.from_key(projection.domain,result)
      end
      out[#out+1]=entry
    end
  end
  return out
end

local function source_of(x)
  if sets.is(x) then return x end
  return es[x] and es[x].source
end
local function owned(t)
  if ds[t] then return ds[t].project end
  local s=sets.state(t)
  if ds[t] then return ds[t].project end
  local formula=rawget(s,'formula')
  if formula then return formula.left and owned(formula.left) or formula.right and owned(formula.right) end
  if s.parts then for _,v in ipairs(s.parts) do local p=owned(v); if p then return p end end end
end
local function all_types(t)
  local s=sets.state(t)
  if s.tag=='union' then return s.parts end
  return {t}
end
M.source_of=source_of
local function attach(t,p,row)
  ds[t]={project=p,type=t,value=row}
  M.project_state(p).dimensions[#M.project_state(p).dimensions+1]=t
  M.project_state(p).by_key[sets.state(t).key]=t
  if row and engine.state(row).plan then
    local plan=engine.state(row).plan
    sources_by_plan[plan]=t
    require("typeql.ast").bind_target(t,plan)
    require('typeql.native').request{operation='catalog',method='source',project=M.project_state(p).id,
      type=sets.state(t).key,source={plan=plan.id,identity=plan.identity or '__fact'}}
  end
  return t
end
function M.attach_source(p,t,row)
  local value=attach(t,p,row)
  scope.remember(t)
  return value
end
function M.source_dimension(row)
  return sources_by_plan[engine.state(row).plan]
end
local function identity(row,dimension)
  local state=engine.state(row)
  local fact=engine.field(row,(state.plan and state.plan.identity) or '__fact')
    or (refs.type_of(row) and engine.field(row,'id'))
  if fact then return fact end
  for _,decl in ipairs(dimension and ds[dimension] and ds[dimension].catalog or {}) do
    local field=es[decl]
    if field and field.identity then local value=engine.field(row,field.name);if value then return value end end
  end
end
backing=function(t,p)
  if not ds[t] then require('typeql.runtime.declarations').materialize(t) end
  if ds[t] and ds[t].value then return ds[t].value end
  if ds[t] and ds[t].operation then
    local records=require("typeql.runtime.declarations")
    local row=records.set_source(t,true)
    ds[t].value=row;ds[t].enumerated=ds[t].operation~="product"
    return row
  end
  p=p or owned(t); assert(p,'dimension has no physical or virtual source: '..tostring(t))
  if not ds[t] then attach(t,p) end
  local row=backing(require('typeql.runtime.declarations').adopt(p,t))
  ds[t].value=row
  return row
end
sets.on_operation=function(op,t,a,b)
  local p=owned(a) or owned(b)
  if not p then return t end
  assert(not owned(a) or not owned(b) or owned(a)==owned(b),'set operands belong to different projects')
  ds[t]={type=t,project=p,operation=op,left=a,right=b}
  return t
end
function M.product(raw_fields, options)
  local entries=sets.product_entries(raw_fields)
  for _,entry in ipairs(entries) do assert(sets.is(entry.value),'product fields must be dimensions') end
  local binary=entries[1].value
  for i=2,#entries do binary=binary*entries[i].value end
  local named=sets.named_product(entries,binary)
  local state=ds[binary]
  if state then named=sets.on_operation('product',named,state.left,state.right) end
  if options and options.name then
    assert(type(options.name)=='string' and options.name:match('^[%a_][%w_]*$'),'invalid product name')
    local alias=sets.alias(named,options.name,scope.location())
    ds[alias]=ds[named]
    return alias
  end
  return named
end
function M.values(p,name,dtype,values,identity_name)
  assert(sets.is(dtype),'values expects an element dimension')
  assert(sets.state(sets.carrier(dtype)).tag=='atom','values expects one scalar carrier; construct tuples with *')
  local t=sets.empty
  for _,value in ipairs(values) do
    if not rawequal(value,M.null) then
      if facts[value] then
        assert(M.contains(dtype,value),'value has an incompatible dimension');value=facts[value].value
      end
      assert(M.accepts_literal(dtype,value),'value does not belong to '..sets.name(dtype)..': '..tostring(value))
      if temporal.info(dtype) and temporal.info(dtype).kind=='instant' then value=temporal.normalize(value) end
      if type(value)=='number' then assert(value==value and math.abs(value)<math.huge,'set values must be finite') end
      t=sets.union(t,sets.literal(value,sets.carrier(dtype)))
    end
  end
  t=sets.alias(t,name,scope.location())
  ds[t]={project=p,type=t,operation='union',element_type=dtype,literal_identity=identity_name}
  ds[t].scalar_type=t
  local ps=M.project_state(p)
  ps.finite_dimensions=ps.finite_dimensions or {}
  ps.finite_dimensions[#ps.finite_dimensions+1]=t
  backing(t,p)
  scope.register(t,{kind='dimension',name=name,dimension=t,definition=scope.location()})
  return t
end
M.backing=backing
local function view(dtype,row,p,origin)
  local t=sets.alias(dtype,sets.name(dtype))
  ds[t]={type=dtype,value=row,project=p,view=true}
  local inherited=ds[origin or dtype]
  if inherited then
    ds[t].declared_parent=inherited.declared_parent
    ds[t].row_fields=inherited.row_fields
    ds[t].lifted_fields=inherited.lifted_fields
    ds[t].group_result=inherited.group_result
    ds[t].masked_fields=inherited.masked_fields
    ds[t].imported_fields=inherited.imported_fields
    if inherited.catalog then M.catalog(t,inherited.catalog) end
  end
  return t
end
M.view=view
sets.rename=function(t,name,doc)
  if not ds[t] then return sets.alias(t,name) end
  local result=sets.alias(t,name,scope.location())
  sets.state(result).description=doc or sets.state(result).description
  local state={};for k,v in pairs(ds[t]) do state[k]=v end
  ds[result]=state
  -- A named filtered population is its own type alias. Keep that name when
  -- unions inspect its type, including branches not exported on their own.
  if sets.state(M.type_of(t)).filtered then state.type=result end
  if state.value then state.value=engine.invoke(state.value,'named',name,doc) end
  if state.catalog then M.catalog(result,state.catalog) end
  return result
end
wrap=function(raw,dtype,source,extra)
  if not engine.is_metric(raw) then return raw end
  if engine.state(raw).shape=='row' then
    if not dtype or sets.equal(dtype,sets.any) then return require('typeql.dimensions.schema').inferred(raw) end
    return view(dtype or engine.state(raw).type,raw,engine.state(raw).project)
  end
  local x=setmetatable({},expr_mt)
  local s={value=raw,type=dtype or engine.state(raw).returns,
    source=source or sources_by_plan[engine.state(raw).source],project=engine.state(raw).project}
  for k,v in pairs(extra or {}) do s[k]=v end
  es[x]=s; return x
end
M.wrap=wrap
function M.attach_declaration(p,domain,name,returns,raw,options)
  options=options or {}
  local decl=setmetatable({},decl_mt)
  if options.identity then
    returns=types.state(engine.state(raw).type).base or returns
  end
  es[decl]={declaration=true,domain=domain,type=returns,source=domain,project=p,
    name=name,internal=name,value=raw,identity=options.identity,inverse=options.unique,formula=options.formula,
    definition=options.definition or scope.location(),doc=options.doc,imported=true,result_local=options.result_local==true}
  M.declaration_changed(decl)
  record_declaration(p,decl)
  scope.register(decl,{kind='metric',name=name,domain=domain,definition=es[decl].definition})
  return decl
end
function M.declare(p,domain,name,returns,options)
  assert(sets.is(domain),'metric domain must be a dimension')
  if type(returns)=='function' then
    assert(options==nil,'inferred metric formula does not accept a fourth argument')
    options={formula=returns};returns=nil
  elseif type(returns)=='table' and not sets.is(returns) then
    assert(options==nil,'inferred metric options do not accept a fourth argument')
    options=returns;returns=nil
  end
  assert(returns==nil or sets.is(returns),'metric result must be a dimension')
  assert(type(name)=='string' and name:match('^[%a_][%w_]*$'),'invalid metric name')
  if type(options)=='function' then options={formula=options} end
  options=options or {}
  if not options.formula then return require('typeql.runtime.declarations').metric(p,domain,name,returns,options) end
  return require('typeql.runtime.declarations').formula(p,domain,name,returns,options)
end
-- Access through products is distinct from inclusion of tuple facts. Each
-- path records its carrier and whether it exists on every union alternative.
function M.accessible_types(dtype)
  local result=sets.request('accessible',dtype)
  for _,part in ipairs(result) do part.type=sets.from_key(part.type) end
  return result
end
local function decode_candidates(entries,available)
  local candidates={}
  for _,entry in ipairs(entries or {}) do
    local candidate={};for k,v in pairs(available[entry.id]) do candidate[k]=v end
    candidate.path=entry.path;candidate.result_local=entry.result_local
    if #entry.aliases>0 then
      candidate.name_aliases={}
      for _,id in ipairs(entry.aliases) do local alias=available[id]
        candidate.name_aliases[#candidate.name_aliases+1]={namespace=alias.namespace,name=alias.entry.name,path=alias.export_path}
      end
    end
    candidates[#candidates+1]=candidate
  end
  return candidates
end
local function native_candidates(receiver,name,context,method)
  local cached=context and context._engine_catalog
  if cached and rawequal(cached.receiver,receiver) and method~='catalog' and method~='interface' then
    local entry=cached.value.entries[name]
    return entry and decode_candidates(method=='resolve' and entry.best or entry.candidates,cached.available) or {},entry and entry.full or false
  end
  local receiver_state=ds[receiver] or es[receiver]
  local project=receiver_state and receiver_state.project or owned(M.type_of(receiver))
  local available=context and context._available or scope.candidates(context,name)
  local synced={}
  if project then M.sync_declarations(project);synced[project]=true end
  local declarations=require('typeql.json').array()
  local domains={}
  local selected=#require('typeql.namespaces').selected(context)>0
  for id,candidate in ipairs(available) do
    local state=es[candidate.value]
    if state and state.declaration and (not project or require('typeql.project').state(state.project).native_id==require('typeql.project').state(project).native_id) then
      if not synced[state.project] then M.sync_declarations(state.project);synced[state.project]=true end
      local domain=unview(state.domain)
      domains[#domains+1]=domain
      declarations[#declarations+1]={id=id,declaration=state.native_id,domain=not project and sets.state(domain).key or nil,name=candidate.entry.name,
        namespace=candidate.namespace,export_path=candidate.export_path,result_local=state.result_local==true,
        rank=candidate.rank,namespace_rank=candidate.namespace_rank,
        visibility=M.declaration_visibility(candidate.value,receiver),eligible=true}
    end
  end
  if selected then
    local values={}
    for _,entry in ipairs(declarations) do if entry.eligible then values[#values+1]=available[entry.id].value end end
    local _,ids=require('typeql.namespaces').prepare_semantic_ids(values)
    for _,entry in ipairs(declarations) do if entry.eligible then entry.semantic_id=ids[available[entry.id].value] end end
  end
  local options={types=domains,declarations=declarations,name=name,selected_namespaces=selected,
    receiver_metric=receiver_state and receiver_state.value and engine.state(receiver_state.value).native_id}
  local result=sets.request(method or 'candidates',M.type_of(receiver),nil,options)
  if method=='catalog' or method=='interface' then
    context._engine_catalog={receiver=receiver,available=available,value=result}
    return result
  end
  local decoded=decode_candidates(result.candidates,available)
  return decoded,result.full
end
local function candidates(receiver,name,context) return native_candidates(receiver,name,context,'candidates') end
resolve=function(receiver,name,context)
  local supplied=context or scope.capture()
  context={};for k,v in pairs(supplied) do context[k]=v end
  context.values={};for k,v in pairs(supplied.values or {}) do context.values[k]=v end
  context.values.__receiver=receiver
  -- Projected output columns stay local when namespaces are selected.
  -- They are part of this result, not additional imported declarations.
  local owner=ds[receiver]
  if owner and (owner.group_result or owner.row_fields) then
    context._available={}
    for _,candidate in ipairs(supplied._available or scope.candidates(context,name)) do
      context._available[#context._available+1]=candidate
    end
    for _,decl in ipairs(owner.catalog or {}) do
      local state=es[decl]
      if state and state.result_local and state.name==name then
        local found=false
        for _,candidate in ipairs(context._available) do if candidate.value==decl then found=true;break end end
        if not found then context._available[#context._available+1]={value=decl,entry=scope.entry(decl),origin='local',rank=100} end
      end
    end
  end
  local best,full=native_candidates(receiver,name,context,'resolve')
  if #best>1 then
    local origins={}
    for _,v in ipairs(best) do local d=es[v.value].definition
      origins[#origins+1]=(v.namespace and (v.namespace..'.'..v.entry.name..' at ') or '')..d.path..':'..d.line..(#v.path>0 and ' via .'..table.concat(v.path,'.') or '')
    end
    table.sort(origins)
    error('ambiguous metric '..name..' for '..sets.name(M.type_of(receiver))..': '..table.concat(origins,', '),3)
  end
  return best[1],full
end
M.resolve=resolve
local function transform(value,seen)
  if require('typeql.contract').is_field(value) then return value end
  if fields.is_fields(value) then
    local entries={}
    for _,entry in ipairs(value:entries()) do entries[#entries+1]={entry.name,transform(entry.value,seen),entry.description} end
    return fields.new(entries)
  end
  if M.is(value) or M.is_value(value) then return M.unwrap(value) end
  if rawequal(value,M.null) then return nil end
  if not require('typeql.util').is_plain(value) then return value end
  seen=seen or {}; if seen[value] then return seen[value] end
  local out={};seen[value]=out
  for k,v in pairs(value) do out[k]=transform(v,seen) end
  return out
end
M.transform=transform
-- Parsing a representation is explicit. A date-shaped Lua string is still
-- a String fact; it cannot silently belong to the disjoint Time carrier.
local function membership_request(method,dimension,value,dtype,prepare)
  local json=require('typeql.json')
  local native=require('typeql.native')
  local handles,types,builtins,views={}, {}, {}, json.array()
  local common,keys=builtin_inputs()
  builtins=keys;for _,t in ipairs(common) do types[#types+1]=t end
  local function type_handle(t)
    if handles[sets.state(t).key] then return end
    handles[sets.state(t).key]=t
    if ds[t] and ds[t].view then views[#views+1]=sets.state(t).key end
    local state=sets.state(t)
    if state.tag=='not' then type_handle(state.value) end
    for _,part in ipairs(state.parts or {}) do type_handle(part) end
  end
  type_handle(dimension)
  local function encode(value)
    if rawequal(value,M.null) or value==nil then return json.null end
    if facts[value] then
      local fact=facts[value];types[#types+1]=fact.type
      return {['$typeql_fact']={type=sets.state(fact.type).key,value=native.scalar(fact.value)}}
    end
    if require('typeql.util').is_plain(value) then
      local out={};for name,child in pairs(value) do out[name]=encode(child) end;return out
    end
    return native.scalar(value)
  end
  local options={types=types,builtins=builtins,view_keys=views,value=encode(value)}
  if prepare then return sets.prepare(method,dimension,dtype,options),handles end
  return sets.request(method,dimension,dtype,options),handles
end
function M.accepts_literal(dtype,value)
  local result=membership_request('accepts_literal',dtype,value);return result
end

local fact_mt={__newindex=function() error('facts are immutable',2) end}
fact_mt.__tostring=function(x) return rawequal(x,M.unit) and 'unit' or (sets.name(facts[x].type)..'('..tostring(facts[x].value)..')') end
fact_mt.__eq=function(a,b)
  if not facts[a] or not facts[b] then return false end
  return sets.request('fact_equal',facts[a].type,facts[b].type,{value=facts[a].value,other_value=facts[b].value})
end

function M.value(dtype,value)
  assert(sets.is(dtype),'value expects a dimension')
  assert(sets.state(sets.carrier(dtype)).tag=='atom','value expects one scalar carrier')
  assert(M.accepts_literal(dtype,value),'invalid literal for '..sets.name(dtype)..': '..tostring(value))
  if temporal.info(dtype) and temporal.info(dtype).kind=='instant' then value=temporal.normalize(value) end
  if rawequal(value,M.null) or value==nil then return M.null end
  if sets.equal(dtype,sets.Unit) then return M.unit end
  local fact=setmetatable({},fact_mt)
  facts[fact]={type=dtype,value=value}
  return fact
end
M.unit=setmetatable({},fact_mt)
facts[M.unit]={type=sets.Unit,value='unit'}
function M.contains(dimension,value)
  require('typeql.runtime.declarations').materialize(dimension)
  assert(sets.is(dimension),'contains expects a dimension')
  if rawequal(value,M.null) or value==nil or facts[value] or not M.is(value) then local result=membership_request('contains_literal',dimension,value);return result end
  local raw=M.unwrap(value)
  if sets.is(value) then raw=assert(identity(raw),'dimension needs an identity') end
  local source=source_of(value)
  local packet,handles=membership_request('membership',dimension,nil,M.type_of(value),true)
  local project=engine.state(raw).project
  packet.project=project and M.project_state(project).id
  for _,target in pairs(handles) do
    local st=ds[target]
    if st and st.project then
      local root=backing(target,project)
      local key=identity(root,target)
      if key then
        local ast=require('typeql.ast')
        require('typeql.native').request{operation='catalog',method='source',project=M.project_state(st.project).id,
          type=sets.state(target).key,source={expression=ast.id(engine.state(key).expression),source=ast.source(engine.state(key).source)}}
      end
    end
  end
  local rs=engine.state(raw)
  return wrap(engine.build{project=rs.project,source=rs.source,returns=sets.Bool,parents={raw},
    _builder={tag='membership',semantics=packet,expression=require('typeql.ast').id(rs.expression),formula=require('typeql.ast').id(rs.formula or rs.expression)}},
    sets.Bool,source,{member_of=dimension,member=value})
end

apply=function(declaration,receiver)
  local records=require('typeql.runtime.declarations')
  local value=records.call(declaration,receiver);records.materialize(value)
  return value
end
M.apply=apply
local methods={}
function methods:keys(names)
  assert(type(names)=='table','keys expects a map of names to 1-based group key positions')
  for name in pairs(names) do assert(not methods[name],'group key conflicts with operation '..name) end
  local raw=engine.name_group_keys(M.unwrap(self),names)
  return wrap(raw,sets.is(self) and nil or M.type_of(self),source_of(self))
end
function M.group_key(receiver,name)
  local owner=ds[receiver] or es[receiver]
  local raw=owner and owner.value
  local source=raw and engine.state(raw).source
  if not source or source.tag~='group' then return nil end
  local index=(source.key_names or {})[name] or tonumber(name:match('^_(%d+)$'))
  if not index then return nil end
  local key=source.dimensions[index]
  assert(key,'group key index out of range: '..name)
  local aligned=engine.group_key(key,source)
  return wrap(aligned,engine.state(aligned).returns,sets.is(receiver) and receiver or source_of(receiver))
end
function methods:fact()
  return wrap(assert(identity(backing(self),self),'dimension has no scalar identity'),M.type_of(self),self)
end
-- Identity aliases and a single grouping key return the current fact. They
-- are useful in formulas, but are not relationships to another entity.
function M.identity_reference_inputs(value)
  local state=es[value]
  if not state then return nil end
  if state.decl then return M.identity_reference_inputs(state.decl) end
  local domain=state.domain or state.source
  if not domain or not state.value then return nil end
  local owner=ds[domain]
  local fact=owner and owner.value and identity(owner.value)
  return {left=sets.state(state.type).key,right=sets.state(M.type_of(domain)).key,metric=engine.state(state.value).native_id,
    fact=fact and engine.state(fact).native_id}
end
function M.is_identity_reference(value)
  local inputs=M.identity_reference_inputs(value)
  if not inputs then return false end
  local state=es[value];if state and state.decl then return M.is_identity_reference(state.decl) end
  return sets.request('identity_reference',state.type,sets.from_key(inputs.right),inputs)
end
function methods:import(specification)
  require("typeql.runtime.declarations").materialize(self)
  assert(sets.is(self),'metric imports require a dimension')
  return require('typeql.dimensions.schema').import(self,specification)
end
function M.catalog(t,catalog)
  local state=ds[t]
  if not state.view then
    local previous=state.catalog_snapshot or {}
    local changed=#previous~=#catalog
    for i,decl in ipairs(catalog) do if previous[i]~=decl then changed=true;break end end
    if changed then
      state.graph_revision=(state.graph_revision or 0)+1
      local ps=M.project_state(state.project);ps.revision=ps.revision+1
      local N=package.loaded['typeql.namespaces'];if N then N.model_changed(state.project,t,state.catalog) end
      state.catalog_snapshot={table.unpack(catalog)}
    end
  end
  ds[t].catalog=catalog
  local members={};for _,decl in ipairs(catalog) do members[decl]=true end
  ds[t].catalog_members=members
  scope.export(t,catalog)
  return t
end
function M.row_fields(t) ds[t].row_fields=true;return t end
function methods:materialization() return engine.state(M.unwrap(self)).materialization end
function methods:reverse_binding() local state=engine.state(M.unwrap(self));return state.project:_reverse_binding(state.plan) end
function methods:get_matrix(context) return M.matrix(self,context) end
function methods:interface(context,options)
  options=options or {}
  require('typeql.runtime.declarations').materialize(self)
  context=context or scope.capture()
  local supplied=context
  context={};for k,v in pairs(supplied) do context[k]=v end
  context.values={};for k,v in pairs(supplied.values or {}) do context.values[k]=v end
  context.values.__receiver=self
  local owner=ds[self] or (es[self] and ds[es[self].source])
  -- Decode row declarations before ranking their lexical provenance.
  if owner and (owner.group_result or owner.row_fields) then for _ in ipairs(owner.catalog or {}) do end end
  context._available=scope.candidates(context)
  if es[self] and es[self].value and engine.state(es[self].value).shape=='struct' then
    local original=engine.invoke(es[self].value,'interface')
    local items={}
    for _,entry in ipairs(original.metrics) do items[#items+1]={name=entry.name,metric=wrap(entry.metric,nil,source_of(self)),description=entry.description,rank=1} end
    return {metrics=items,functions=original.functions,common_functions=original.common_functions}
  end
  if owner and (owner.group_result or owner.row_fields) then
    -- Reuse lexical provenance, but take native handles' metadata from this row.
    local present={};for _,entry in ipairs(context._available) do local state=es[entry.value];present[state and state.native_id or entry.value]=entry end
    for _,decl in ipairs(owner.catalog or {}) do local state=es[decl]
      if state and state.result_local then
        local candidate=present[state.native_id]
        if candidate then candidate.value=decl;candidate.entry=scope.entry(decl)
        else context._available[#context._available+1]={value=decl,entry=scope.entry(decl),origin='local',rank=100} end
      end
    end
  end
  local catalog=native_candidates(self,nil,context,'interface')
  local names={};for _,name in ipairs(catalog.names) do names[name]=true end
  local N=require('typeql.namespaces')
  local selected=N.selected(context)
  local items={}
  for _,part in ipairs(M.accessible_types(M.type_of(self))) do
    if #part.projection==1 then
      local name=part.projection[1]
      local ok,value=pcall(function() return member(self,name) end)
      if ok and value then
        names[name]=nil
        items[#items+1]={name=name,metric=value,rank=1,origin='projection',projection={name}}
      end
    end
  end
  for name in pairs(names) do
    local ok,candidate,full=pcall(resolve,self,name,context)
    if ok and candidate then
      local s=es[candidate.value]
      local applied,value
      if options.semantic then
        local result_type=sets.from_key(catalog.entries[name].result,catalog)
        local owner=ds[self] or es[self]
        local raw=owner and owner.value
        local field=raw and ((engine.state(raw).field_map or {})[name] or (engine.state(raw).semantic_fields or {})[name])
        value=wrap(field or s.value,result_type,self,{decl=candidate.value,identity_owner=s.identity and self or nil})
        applied=true
      else applied,value=pcall(function() return apply(candidate.value,project_receiver(self,candidate.path)) end) end
      if not applied then
        local failure=value
        value=setmetatable({},expr_mt)
        es[value]={type=sets.from_key(catalog.entries[name].result,catalog),
          source=self,project=s.project,decl=candidate.value,lowering_error=tostring(failure)}
      end
      items[#items+1]={name=name,metric=value,description=s.doc,
        definition=s.definition,origin=candidate.origin,rank=full and 1 or 2,domain=s.domain,projection=candidate.path,
        namespace=candidate.namespace,namespace_rank=candidate.namespace_rank,export_path=candidate.export_path,export_name=candidate.entry.name,
        name_aliases=candidate.name_aliases,
        semantic_id=candidate.namespace and N.semantic_id(candidate.value)..(#candidate.path>0 and '|projection='..table.concat(candidate.path,'.') or '')}
    elseif not ok then items[#items+1]={name=name,error=candidate,rank=3} end
  end
  if #selected>0 and not options.all_namespaces then
    table.sort(items,function(a,b)
      local x,y=a.namespace_rank or 0,b.namespace_rank or 0
      return x==y and a.name<b.name or x<y
    end)
    local unique,seen={},{}
    for _,entry in ipairs(items) do
      local previous=entry.semantic_id and seen[entry.semantic_id]
      if previous then
        previous.name_aliases=previous.name_aliases or {}
        previous.name_aliases[#previous.name_aliases+1]={name=entry.export_name or entry.name,namespace=entry.namespace,path=entry.export_path,definition=entry.definition}
      else
        unique[#unique+1]=entry
        if entry.semantic_id then seen[entry.semantic_id]=entry end
      end
    end
    items=unique
  end
  local own=ds[self] or es[self]
  local grouped=own and own.value and engine.state(own.value).source
  if grouped and grouped.tag=='group' then
    local names={};for name in pairs(grouped.key_names or {}) do names[name]=true end
    for index in ipairs(grouped.dimensions) do names['_'..index]=true end
    local existing={};for _,entry in ipairs(items) do existing[entry.name]=true end
    for name in pairs(names) do if not existing[name] then
      items[#items+1]={name=name,metric=M.group_key(self,name),rank=1,origin='group-key',group_key=true}
    end end
  end
  table.sort(items,function(a,b) if a.rank~=b.rank then return a.rank<b.rank end return a.name<b.name end)
  local ok,raw
  if not options.semantic or owner or es[self] then ok,raw=pcall(M.unwrap,self) end
  if not ok then raw=nil end
  if not raw and not options.semantic then
    local project=(owner and owner.project) or require("typeql.project").new()
    raw=engine.literal(project,nil,nil,M.type_of(self))
  end
  local info=es[self] and temporal.info(es[self].type)
  local interface=engine.builtin_interface(raw,{type=M.type_of(self),dimension_kind=sets.is(self) and 'dimension' or 'metric',
    temporal_kind=info and info.kind})
  return {metrics=items,functions=interface.functions,common_functions=interface.common_functions}
end
-- Normalize a metric's support, never its truthiness. Bool false is defined.
function M.witness(value)
  if rawequal(value,M.null) or value==nil then return M.null end
  if not M.is(value) then return M.unit end
  local s=assert(es[value],'membership witness expects a scalar metric')
  local condition=engine.invoke(s.value,'is_not_null')
  local unit=engine.literal(s.project,'unit',s.value and engine.state(s.value).source,sets.Unit)
  local raw=engine.invoke(condition,'choose',unit,nil)
  local result=sets.request('defined_type',s.type,nil,{types={sets.Unit},unit=sets.state(sets.Unit).key})
  local dtype=sets.from_key(result)
  return wrap(raw,dtype,s.source)
end
function M.membership(dimension,...)
  assert(sets.is(dimension),'membership expects a dimension')
  if select('#',...)==0 then return function(x) return M.membership(dimension,x) end end
  local value=...
  if value==nil or rawequal(value,M.null) then return M.null end
  local condition=M.contains(dimension,value)
  if not M.is(condition) then return condition and M.unit or M.null end
  local raw=M.unwrap(condition)
  -- contains can inspect Null; a membership metric remains strict.
  local input=sets.is(value) and M.unwrap(value:fact()) or M.unwrap(value)
  raw=engine.invoke(raw,'and_',engine.invoke(input,'is_not_null'))
  return wrap(engine.invoke(raw,'choose',engine.literal(engine.state(raw).project,'unit',engine.state(raw).source,sets.Unit),nil),
    sets.union(sets.Unit,sets.Null),source_of(value),{member_of=dimension,member=value})
end
function methods:membership(...)
  if sets.is(self) then return M.membership(self,...) end
  local value=...
  if select('#',...)>0 then return M.witness(apply(self,value)) end
  return M.witness(self)
end
function methods:defined()
  local s=assert(es[self],'defined expects a metric')
  local row=backing(assert(s.source,'metric has no source'))
  local filtered=engine.invoke(row,'filter',engine.invoke(M.unwrap(M.witness(self)),'is_not_null'))
  return view(unview(s.source),filtered,s.project)
end
function methods:from(physical,builder)
  local target=backing(self)
  local p=ds[self].project
  local named=type(physical)=='table' and not M.is(physical)
  local sources=physical
  if named then
    sources={}
    for name,source in pairs(physical) do
      assert(type(name)=='string' and name~='', 'from sources require nonempty string names')
      assert(M.is(source), 'from source '..name..' must be a materialized model or finite catalog')
      sources[name]=M.unwrap(source)
    end
    assert(next(sources), 'from expects at least one explicitly selected source')
    assert(type(builder)=='function', 'from with named sources requires a builder function')
  else sources=M.unwrap(physical) end
  local read_builder
  if type(builder)=='function' then read_builder=function(read)
    local function physical_view(source,raw)
      local result=view(M.type_of(source),raw,p)
      ds[result].physical=true
      return result
    end
    local input
    if named then
      input={}
      for name,raw in pairs(read) do input[name]=physical_view(physical[name],raw) end
    else input=physical_view(physical,read) end
    local values=builder(input)
    if M.is(values) then
      local raw=M.unwrap(values)
      local candidate=resolve(self,'id',scope.capture())
      local declaration=candidate and es[candidate.value]
      local field=engine.state(raw).field_map.id
      -- A reverse binding assigns a carrier key to this target entity, just
      -- as the field-map form below does for its internal identity field.
      if declaration and (declaration.identity or declaration.internal=='__fact') and field
        and sets.subtype(engine.state(field).returns,declaration.type) then
        raw=engine.invoke(raw,'assign',{id=engine.dimension_cast(field,refs.type_of(target))})
      end
      return raw
    end
    local out={}
    for key,value in pairs(values) do
      local internal=type(key)=='table' and es[key] and es[key].internal or key
      local is_identity=internal=='__fact'
      local identity_type
      if type(internal)=='string' then
        local candidate=resolve(self,internal,scope.capture())
        if candidate then
          local declaration=es[candidate.value]
          internal=declaration.internal;is_identity=declaration.identity or internal=='__fact'
          identity_type=declaration.type
        end
      end
      out[internal]=M.unwrap(value)
      if is_identity and (not identity_type or sets.subtype(M.type_of(value),identity_type)) then out[internal]=engine.dimension_cast(out[internal],refs.type_of(target)) end
    end
    return engine.model(p,{name='reverse_'..sets.name(self):gsub('[^%w_]','_'),metrics=out})
  end else read_builder=builder end
  p:_reverse_from(target,sources,read_builder)
  return self
end
function methods:in_(dimension) return M.contains(dimension,self) end
function methods:not_in(dimension) return M.contains(dimension,self):not_() end
function methods:returns() return M.type_of(self) end
function methods:ir() return engine.invoke(M.unwrap(self),'ir') end
local function read_fields(self,method)
  local entries={}
  for _,entry in ipairs(engine.invoke(M.unwrap(self),method):entries()) do
    entries[#entries+1]={entry.name,require('typeql.runtime.declarations').member(self,entry.name),entry.description}
  end
  return fields.new(entries)
end
function methods:metrics() return read_fields(self,'metrics') end
function methods:storage_fields() return read_fields(self,'storage_fields') end
member=function(receiver,key)
  local state=es[receiver]
  if state and rawget(state,'member_namespace') then
    return require('typeql.runtime.declarations').member(state.namespace_receiver,key,state.member_namespace)
  end
  return methods[key] or require('typeql.dimensions.schema').catalog_method(receiver,key)
    or require('typeql.runtime.declarations').member(receiver,key)
end
project_receiver=function(receiver,path)
  if #path==0 then return receiver end
  local raw=M.unwrap(receiver)
  local builtin_types,builtins=builtin_inputs()
  local semantics,preferred=sets.prepare('scalar_result',M.type_of(receiver),nil,{types=builtin_types,builtins=builtins})
  local response=require('typeql.native').request{operation='group_projection',receiver=engine.state(raw).native_id,
    path=require('typeql.json').array(path),semantics=semantics}
  if response~=require('typeql.json').null then
    local value=engine.materialize(response,{project=engine.state(raw).project,source=engine.state(raw).source},preferred)
    return wrap(value,engine.state(value).returns,receiver)
  end
  for _,side in ipairs(path or {}) do receiver=member(receiver,side) end
  return receiver
end
sets.lookup=member
sets.apply=function(receiver,arg)
  if M.is_expr(arg) then return M.contains(receiver,arg) end
  return M.contains(receiver,arg)
end
expr_mt.__index=member
expr_mt.__tostring=function(x) local s=es[x];return s and (sets.name(s.type)..'['..tostring(s.source)..']') or '<detached metric>' end
expr_mt.__eq=function(a,b)
  if rawequal(a,M.null) then return sets.equal(M.type_of(b),sets.Null) end
  if rawequal(b,M.null) then return sets.equal(M.type_of(a),sets.Null) end
  return rawequal(a,b)
end
expr_mt.__newindex=function() error('metrics are immutable',2) end
decl_mt.__index=function(x,key)
  if key=='inverse' then return function(_,value)
    assert(es[x].inverse,'metric is not invertible')
    if rawequal(value,M.null) or value==nil then return M.null end
    local s=es[x]
    local root=backing(s.domain)
    assert(s.project:_reverse_binding(engine.state(root).plan),
      'inverse application requires an explicitly selected physical source')
    local input=M.is(value) and M.unwrap(value) or engine.invoke(s.value,'literal',value)
    local found=engine.lookup_unique(input,s.value,identity(root))
    return wrap(found,sets.union(s.domain,sets.Null),source_of(value) or s.domain)
  end end
  return member(x,key)
end
decl_mt.__call=apply
decl_mt.__tostring=function(x) return sets.name(es[x].domain)..'.'..es[x].name end
decl_mt.__newindex=expr_mt.__newindex
decl_mt.__eq=expr_mt.__eq
for _,mt in ipairs{expr_mt,decl_mt} do
  for symbol,name in pairs{['+']='__add',['-']='__sub',['*']='__mul',['/']='__div',['..']='__concat'} do
    mt[name]=function(a,b) return require('typeql.runtime.declarations').binary(a,b,symbol) end
  end
  mt.__unm=function(value) return require('typeql.runtime.declarations').unary(value,'-') end
  mt.__call=function(value,...) return require('typeql.runtime.declarations').call(value,...) end
end
function M.physical(p,name,columns,storage)
  local row=p:_model {name=name,metrics=transform(columns)}
  storage=storage or {}; storage.database=storage.database or 'DEFAULT'; storage.table=storage.table or name
  row=row:materialized_as(storage)
  local dtype
  for _,v in pairs(columns) do if es[v] then dtype=unview(es[v].source);break end end
  assert(dtype,'physical table needs at least one semantic metric')
  local result=view(dtype,row,p); ds[result].physical=true
  return result
end
function M.pair(...)
  local components=expressions(table.pack(...))
  local raw=engine.pair(table.unpack(transform(components),1,components.n))
  local dtype=M.type_of(components[1])
  for i=2,components.n do dtype=sets.product(dtype,M.type_of(components[i])) end
  return wrap(raw,dtype,source_of(components[1]),{components=components})
end
-- A tuple is a product-valued metric; unlike a grouping-key pair it can be
-- stored, projected, returned by a formula and lifted through row unions.
function M.tuple(left,right)
  if right==nil and not M.is(left) then
    local entries={}
    for i,entry in ipairs(sets.product_entries(left)) do entries[i]={name=entry.name,value=entry.value} end
    local type_fields={}
    local values={}
    for i,entry in ipairs(entries) do values[i]=entry.value end
    expressions(values)
    for i,entry in ipairs(entries) do
      entry.value=values[i]
      type_fields[entry.name]=M.type_of(entry.value)
    end
    local dtype=M.product(type_fields)
    local value=entries[1].value
    for i=2,#entries-1 do value=M.tuple(value,entries[i].value) end
    right=entries[#entries].value
    assert(engine.compatible_source(M.unwrap(value),M.unwrap(right)), 'tuple components must have the same source')
    local p=engine.state(M.unwrap(value)).project
    local raw=engine.scalar_call(M.unwrap(value),'tuple',dtype,{M.unwrap(right)})
    local formula=require('typeql.util').copy_map(engine.state(raw).formula)
    formula.named_fields={}
    for _,entry in ipairs(entries) do
      local state=engine.state(M.unwrap(entry.value))
      formula.named_fields[#formula.named_fields+1]={name=entry.name,value=state.formula or state.expression}
    end
    return wrap(engine.with_formula(raw,formula),dtype,source_of(value),{projection={left=M.unwrap(value),right=M.unwrap(right)}})
  end
  local values=expressions(table.pack(left,right))
  left,right=values[1],values[2]
  assert(engine.compatible_source(M.unwrap(left),M.unwrap(right)), 'tuple components must have the same source')
  local dtype=sets.product(M.type_of(left),M.type_of(right))
  local p=engine.state(M.unwrap(left)).project
  local raw=engine.scalar_call(M.unwrap(left),'tuple',dtype,{M.unwrap(right)})
  return wrap(raw,dtype,source_of(left),{projection={left=M.unwrap(left),right=M.unwrap(right)}})
end
-- Automatic physical recovery can peel an invertible metric off a stored
-- composition. The explicit source of its domain must already be selected.
function M.inverse_catalog(project)
  local out={}
  for _,decl in ipairs((projects[project] or {}).declarations or {}) do
    local state=es[decl]
    if state.inverse then
      local root=backing(state.domain)
      out[#out+1]={name=state.internal,key=state.value,value=identity(root)}
    end
  end
  return out
end

-- Names are a presentation choice over the same semantic set. Prefer a visible
-- alias; otherwise expand compound dimensions without inventing new refinements.
-- Presentation preserves exact sets while finding short visible names for
-- whole types and for sub-unions (for example Good inside Good | Null).
function M.presentation_inputs(context,roots)
  context=context or scope.capture()
  local aliases,seen=context._visible_aliases or {},{}
  local prepared=context._visible_aliases~=nil
  local definitions=package.loaded['typeql.runtime.definitions']
  local type_keys,keys_seen=require('typeql.json').array(),{}
  local function key(t)
    if not sets.is(t) then return end
    local s=sets.state(t)
    if keys_seen[s.key] then return end
    keys_seen[s.key]=true;type_keys[#type_keys+1]=s.key
    for _,name in ipairs{'parent','left','right','primitive'} do key(s[name]) end
    for _,part in ipairs(s.parts or {}) do key(part) end
    for _,field in ipairs(s.fields or {}) do key(field.type) end
  end
  for _,t in ipairs(roots or {}) do key(t) end
  local function add(value,name,rank)
    if sets.is(value) and not M.is_group_result(value) then
      aliases[#aliases+1]={value=unview(value),dimension=value,name=name,rank=rank}
    end
  end
  local function walk(value,name,rank,depth)
    if sets.is(value) then add(value,name,rank); return end
    if not require('typeql.util').is_plain(value) or seen[value] or depth>3 then return end
    local rows=#type_keys>0 and definitions and definitions.visible(value,nil,type_keys)
    if rows then
      for _,row in ipairs(rows) do add(definitions.get(row.id),row.name,rank) end
      return
    end
    seen[value]=true
    for key,child in pairs(value) do if type(key)=='string' then walk(child,key,rank,depth+1) end end
    -- A shared module may also be visible through a shallower lexical path.
    -- Only ancestors are cycles; visiting one alias must not hide another.
    seen[value]=nil
  end
  if not prepared then
    for name,value in pairs(context.values or {}) do walk(value,name,100,0) end
    for _,candidate in ipairs(context._available or scope.candidates(context)) do
      if candidate.entry.kind=='dimension' then add(candidate.value,candidate.entry.name,candidate.rank) end
    end
    table.sort(aliases,function(a,b)
      if a.rank~=b.rank then return a.rank>b.rank end
      if #a.name~=#b.name then return #a.name<#b.name end
      return a.name<b.name
    end)
    if context._display_names then context._visible_aliases=aliases end
  end
  local types,entries={},require('typeql.json').array()
  for i,alias in ipairs(aliases) do
    types[i]=alias.value
    entries[i]={type=sets.state(alias.value).key,name=alias.name,rank=alias.rank}
  end
  types[#types+1]=sets.Bool
  local names,seen=require('typeql.json').object(),{}
  local function remember(t)
    if not t then return end
    local s=sets.state(t);if seen[s.key] then return end;seen[s.key]=true
    if s.name then names[s.key]=s.name end
    for _,key in ipairs{'parent','left','right','value'} do if sets.is(s[key]) then remember(s[key]) end end
    for _,part in ipairs(s.parts or {}) do remember(part) end
    for _,field in ipairs(s.fields or {}) do remember(field.type) end
  end
  for _,dtype in ipairs(roots or {}) do remember(dtype) end
  return {types=types,aliases=entries,names=names,bool=sets.state(sets.Bool).key},aliases
end
function M.decode_display(form,aliases,packet)
  local function decode(form)
    local alias=form.alias_index and aliases[form.alias_index]
    local out={dimension=alias and alias.dimension or sets.from_key(form.type,packet),name=form.name}
    if form.named then out.named=true end
    if form.tag then out.tag=form.tag end
    if form.field_names then out.field_names=form.field_names end
    if form.parts then out.parts={};for i,part in ipairs(form.parts) do out.parts[i]=decode(part) end end
    return out
  end
  return decode(form)
end
-- A graph/inspection context owns one alias inventory and one batch of forms.
-- Contexts are rebuilt at registry/generation boundaries; never cache by name.
function M.prepare_display_forms(context,roots)
  context._display_names={};context._display_forms={};context._visible_aliases=nil
  local values,keys,seen={},require('typeql.json').array(),{}
  local function visit(t)
    if not t then return end
    local shape=sets.state(t)
    if seen[shape.key] then return end
    seen[shape.key]=true;values[#values+1]=t;keys[#keys+1]=shape.key
    for _,name in ipairs{'parent','left','right','value'} do if sets.is(shape[name]) then visit(shape[name]) end end
    for _,part in ipairs(shape.parts or {}) do visit(part) end
    for _,field in ipairs(shape.fields or {}) do visit(field.type) end
  end
  for _,t in ipairs(roots) do visit(t) end
  local inputs,aliases=M.presentation_inputs(context,values)
  for _,t in ipairs(values) do inputs.types[#inputs.types+1]=t end
  inputs.type_keys=keys
  local packet=sets.request('display_form',nil,nil,inputs)
  for key,form in pairs(packet) do
    context._display_forms[key]=M.decode_display(form,aliases,packet)
    context._display_names[key]=form.name
  end
end
function M.display_form(dtype, context)
  context=context or scope.capture()
  local forms=context._display_names and (context._display_forms or {})
  local type_key=sets.state(dtype).key
  if forms and forms[type_key] then return forms[type_key] end
  local inputs,aliases=M.presentation_inputs(context,{dtype})
  local packet=sets.request('display_form',dtype,nil,inputs)
  local result=M.decode_display(packet,aliases,packet)
  if forms then forms[type_key]=result;context._display_forms=forms end
  return result
end
function M.display_type(dtype, context)
  context=context or scope.capture()
  local cache=context._display_names
  local key=sets.state(dtype).key
  if cache and cache[key] then return cache[key] end
  local result=M.display_form(dtype,context).name
  if cache then cache[key]=result end
  return result
end

function M.compile(value)
  local raw=M.unwrap(value)
  local p=engine.state(raw).project
  return p:compile_sql(raw)
end
temporal.install(M)
M.temporal=temporal
return M
