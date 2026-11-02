-- Lua syntax and scope adapters. Declarations and plans share dimension handles.
local sets = require('typeql.dimensions.set')
local scope = require('typeql.dimensions.scope')
local engine = require('typeql.metric')
local types = require('typeql.types')
local result_type = require('typeql.result_type')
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
local es=setmetatable({}, {__index=function(_,value) return engine.syntax(value) end,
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
function M.restore_owner(value,state,id)
  ds[value]=state
  if state.value then
    local plan=engine.state(state.value).plan
    if plan then
      sources_by_plan[plan]=value
      if id then require('typeql.ast').restore_target(value,plan,id) else require('typeql.ast').register_plan(plan,value) end
      if plan.tag=='model' and not state.view then refs.restore(state.value,state.type or value) end
    end
  end
  if state.project then
    local ps=M.project_state(state.project)
    ps.by_key[sets.state(value).key]=value
  end
  if sets.state(value).definition then scope.restore(value,{kind='dimension',dimension=value,name=sets.name(value),definition=sets.state(value).definition}) end
end
function M.restore_expression(state)
  if state.declaration then
    local handles=M.project_state(state.project).handles
    local existing=handles and rawget(handles,state.native_id)
    if existing then return existing end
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
  projects[p]=projects[p] or {id=require('typeql.project').state(p).native_id,declarations={},pending={},dimensions={},by_key={},revision=0}
  return projects[p]
end
local function record_declaration(p,decl)
  local ps=M.project_state(p)
  if ps.append_declaration then ps.append_declaration(decl)
  else ps.declarations[#ps.declarations+1]=decl end
end
local backing,wrap,apply,resolve,lookup,finite_backing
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
    local declaration=ps.handles[entry.id]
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
  local fact=row.fields[(state.plan and state.plan.identity) or '__fact']
    or (refs.type_of(row) and row.fields.id)
  if fact then return fact end
  for _,decl in ipairs(dimension and ds[dimension] and ds[dimension].catalog or {}) do
    local field=es[decl]
    if field and field.identity and row.fields[field.name] then return row.fields[field.name] end
  end
end
backing=function(t,p)
  if ds[t] and ds[t].value then return ds[t].value end
  if ds[t] and ds[t].operation then
    local row=finite_backing(t)
    if row then ds[t].value=row;return row end
  end
  p=p or owned(t); assert(p,'dimension has no physical or virtual source: '..tostring(t))
  if not ds[t] then attach(t,p) end
  serial=serial+1
  local name=sets.name(t):gsub('[^%w_]','_')..'_d'..serial
  local native=require('typeql.native')
  local owner=native.identity('dimension-source-symbol',{project=M.project_state(p).id,key=sets.state(t).key},false)
  name=native.request{operation='storage',method='source_symbol',owner=owner,proposed=name}
  local row=p:_base {name=name,dimension=t,identity=ds[t].representation or types.string,identity_name='__fact'}
  ds[t].value=row
  require('typeql.native').request{operation='catalog',method='source',project=M.project_state(p).id,
    type=sets.state(t).key,source={plan=engine.state(row).plan.id,identity=engine.state(row).plan.identity or '__fact'}}
  return row
end
finite_backing=function(t)
  local d=ds[t]
  local values={sets.String}
  for _,value in ipairs{d.left,d.right,d.element_type} do if value then values[#values+1]=M.type_of(value) end end
  local plan=sets.request('finite_values',M.type_of(t),nil,{types=values,set_operation=d.operation,
    candidate_left=d.left and sets.state(M.type_of(d.left)).key,candidate_right=d.right and sets.state(M.type_of(d.right)).key,
    element_type=d.element_type and sets.state(d.element_type).key,string=sets.state(sets.String).key})
  if plan==require('typeql.json').null then return nil end
  if plan.action=='cross' then return engine.cross_rows(d.project,backing(d.left),backing(d.right)) end
  local kind=sets.from_key(plan.type,plan)
  local identity_name=d.literal_identity or 'value'
  local rows={};for _,value in ipairs(plan.values) do rows[#rows+1]={[identity_name]=value} end
  d.enumerated=true
  return engine.value_rows(d.project,sets.name(t),{{name=identity_name,type=d.scalar_type or kind,unique=true}},rows,identity_name,sets.state(sets.carrier(kind)).key)
end
sets.on_operation=function(op,t,a,b)
  local p=owned(a) or owned(b)
  if not p then return t end
  assert(not owned(a) or not owned(b) or owned(a)==owned(b),'set operands belong to different projects')
  local result=sets.alias(t,sets.name(t))
  ds[result]={type=t,project=p,operation=op,left=a,right=b}
  return result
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
function M.dimension(p,name,representation)
  local definition=scope.location()
  local t=sets.base(name,{definition=definition,project_id=M.project_state(p).id})
  attach(t,p)
  ds[t].representation=representation and representation or types.string
  backing(t)
  scope.register(t,{kind='dimension',dimension=t,name=name,definition=definition})
  return t
end
function M.adopt(p,t,name)
  assert(sets.is(t),'expected dimension expression')
  if name then t=sets.alias(t,name,scope.location()) end
  if not ds[t] then attach(t,p) end
  backing(t,p)
  scope.register(t,{kind='dimension',dimension=t,name=sets.name(t),definition=scope.location()})
  return t
end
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
  if options.inverse and returns and nullable(returns) then error('invertible metric cannot return null on its domain',2) end
  local ps=M.project_state(p)
  local root=backing(domain,p)
  serial=serial+1
  local internal='m'..serial..'_'..name
  local definition=scope.location()
  local native=require('typeql.native')
  local native_id=native.identity('declaration',{project=ps.id,name=name,domain=sets.state(M.type_of(domain)).key,
    module=definition and definition.path})
  internal=native.request{operation='storage',method='source_symbol',owner=native_id,proposed=internal}
  local decl=setmetatable({},decl_mt)
  local value
  if options.formula then
    local compiled=M.expression(options.formula(domain),domain)
    if returns then
      assert(sets.subtype(M.type_of(compiled),returns),'metric formula has incompatible result type')
    else
      returns=M.type_of(compiled)
    end
    value=M.unwrap(compiled)
  elseif name=='id' and options.inverse then
    assert(sets.is(returns),'source metric requires a declared result dimension')
    local representation=returns
    types.configure(refs.type_of(root),representation)
    value=engine.dimension_cast(root.fields.__fact,representation)
    internal='__fact'
  else
    assert(sets.is(returns),'source metric requires a declared result dimension')
    local rt=returns
    value=engine.declare_field(root,internal,rt,{unique=options.inverse,doc=options.doc})
    types.add_property(refs.type_of(root),internal,semantics.new(refs.type_of(root),internal,
      semantics.declare(rt,{unique=options.inverse,doc=options.doc})))
  end
  if options.inverse and nullable(returns) then error('invertible metric cannot return null on its domain',2) end
  es[decl]={native_id=native_id,declaration=true,domain=domain,type=returns,source=domain,project=p,
    name=name,internal=internal,value=value,inverse=options.inverse==true,
    definition=definition,formula=options.formula,implementation=options.implementation,doc=options.doc}
  M.declaration_changed(decl)
  record_declaration(p,decl)
  scope.register(decl,{kind='metric',name=name,domain=domain,definition=definition})
  return decl
end
-- Access through products is distinct from inclusion of tuple facts. Each
-- path records its carrier and whether it exists on every union alternative.
local access_cache=setmetatable({}, {__mode='k'})
function M.accessible_types(dtype)
  if access_cache[dtype] then return access_cache[dtype] end
  local result=sets.request('accessible',dtype)
  for _,part in ipairs(result) do part.type=sets.from_key(part.type) end
  access_cache[dtype]=result
  return result
end
function M.related_type(dtype,target)
  local result=sets.request('related',dtype,target)
  for _,part in ipairs(result.access) do part.type=sets.from_key(part.type) end
  return result.relation~=require('typeql.json').null and result.relation or nil,result.access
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
  local combined=context and context._apply_lookup and not (es[receiver] and es[receiver].projection)
  for id,candidate in ipairs(available) do
    local state=es[candidate.value]
    if state and state.declaration then
      if not synced[state.project] then M.sync_declarations(state.project);synced[state.project]=true end
      local domain=unview(state.domain)
      local eligible=not project or require('typeql.project').state(state.project).native_id==require('typeql.project').state(project).native_id
      if eligible then domains[#domains+1]=domain;if combined then domains[#domains+1]=state.type end end
      declarations[#declarations+1]={id=id,declaration=state.native_id,domain=not project and sets.state(domain).key or nil,name=candidate.entry.name,
        namespace=candidate.namespace,export_path=candidate.export_path,result_local=state.result_local==true,
        rank=candidate.rank,namespace_rank=candidate.namespace_rank,
        lifted=combined and ds[receiver] and (ds[receiver].lifted_fields or {})[state.name]==candidate.value,
        catalog_member=combined and ds[receiver] and (ds[receiver].catalog_members or {})[candidate.value]==true,
        visibility=M.declaration_visibility(candidate.value,receiver),eligible=eligible}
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
  local result,preferred
  if combined and options.receiver_metric then
    local dtype=M.type_of(receiver)
    local chain=require('typeql.json').array();local parent=dtype
    repeat chain[#chain+1]=sets.state(parent).key;local shape=sets.state(parent);parent=shape.filtered and shape.parent or nil until not parent
    local common,builtins=builtin_inputs();for _,t in ipairs(common) do domains[#domains+1]=t end
    local raw=M.unwrap(receiver);local fact=sets.is(receiver) and identity(raw,receiver) or raw
    options.application={dimension=sets.is(receiver),domain_chain=chain,builtins=builtins,fact=fact and engine.state(fact).native_id}
    local request;request,preferred=sets.prepare(method or 'resolve',dtype,nil,options);request.operation='metric_lookup'
    result=sets.decode(require('typeql.native').request(request),preferred)
  else
    result=sets.request(method or 'candidates',M.type_of(receiver),nil,options)
  end
  if method=='catalog' or method=='interface' then
    context._engine_catalog={receiver=receiver,available=available,value=result}
    return result
  end
  local decoded=decode_candidates(result.candidates,available)
  if result.applied and #decoded==1 then decoded[1].application={response=result.applied,preferred=preferred} end
  return decoded,result.full
end
local function candidates(receiver,name,context) return native_candidates(receiver,name,context,'candidates') end
resolve=function(receiver,name,context,apply_lookup)
  local supplied=context or scope.capture()
  context={};for k,v in pairs(supplied) do context[k]=v end
  context.values={};for k,v in pairs(supplied.values or {}) do context.values[k]=v end
  context.values.__receiver=receiver
  context._apply_lookup=apply_lookup==true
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

local application_packets=setmetatable({}, {__mode='k'})
local function application_packet(receiver,domain,result)
  local domains=application_packets[receiver]
  if not domains then domains=setmetatable({}, {__mode='k'});application_packets[receiver]=domains end
  local results=domains[domain]
  if not results then results=setmetatable({}, {__mode='k'});domains[domain]=results end
  local packet=results[result]
  local request,preferred
  if packet then
    request={};for k,v in pairs(packet.request) do request[k]=v end
    preferred=packet.preferred
  else
    local common=builtin_inputs()
    local types={domain,result};for _,t in ipairs(common) do types[#types+1]=t end
    request,preferred=sets.prepare('application',receiver,nil,{types=types})
    if #request.nodes==0 then
      local base={};for k,v in pairs(request) do base[k]=v end
      results[result]={request=base,preferred=preferred}
    end
  end
  return request,preferred
end
apply=function(decl,receiver)
  if rawequal(receiver,M.null) or receiver==nil then return M.null end
  local s=assert(es[decl],'expected metric declaration')
  if not M.is(receiver) then
    if s.implementation then return s.implementation(receiver) end
    error('metric application expects a symbolic fact or dimension',2)
  end
  local rt=M.type_of(receiver)
  local raw=M.unwrap(receiver)
  local root=backing(s.domain)
  local fact=sets.is(receiver) and identity(raw,receiver) or raw
  local projection=es[receiver] and es[receiver].projection
  local bindings=require('typeql.json').object()
  for name,value in pairs(projection or {}) do bindings[name]=engine.state(value).native_id end
  local domain=M.type_of(s.domain)
  local chain=require('typeql.json').array()
  local parent=rt
  repeat chain[#chain+1]=sets.state(parent).key;local shape=sets.state(parent);parent=shape.filtered and shape.parent or nil until not parent
  local _,builtins=builtin_inputs()
  local semantics,preferred=application_packet(rt,domain,s.type)
  semantics.domain=sets.state(domain).key;semantics.result=sets.state(s.type).key
  semantics.domain_chain=chain;semantics.lifted=ds[receiver] and (ds[receiver].lifted_fields or {})[s.name]==decl
  semantics.projection=projection~=nil;semantics.formula=s.formula~=nil and s.formula~=false
  semantics.dimension=sets.is(receiver);semantics.identity=s.identity==true
  semantics.catalog_member=ds[receiver] and (ds[receiver].catalog_members or {})[decl]==true
  semantics.builtins=builtins
  local plan=engine.state(root).plan
  local plans=require('typeql.json').array()
  if plan then plans[1]={id=plan.id,tag=plan.tag,identity=plan.identity} end
  local response=require('typeql.native').request{operation='metric_apply',semantics=semantics,
    project=M.project_state(s.project).id,receiver=engine.state(raw).native_id,value=engine.state(s.value).native_id,
    domain=engine.state(root).native_id,fact=fact and engine.state(fact).native_id,internal=s.internal,name=s.name,
    projection=projection and bindings or nil,source_type=require('typeql.ast').source(refs.type_of(root) or domain),
    graph={version=1,arena=true,plans=plans,source={tag='unit'}}}
  local value=engine.materialize(response,{project=s.project,source=engine.state(raw).source,parents={s.value,raw},_pins={root,domain,raw,s.value}},preferred)
  local public=sets.decode(response.public,preferred)
  return wrap(value,sets.from_key(public.returns,public),source_of(receiver),{decl=decl,identity_owner=s.identity and receiver or nil})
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
function methods:asof(receiver, options)
  local value = engine.asof(M.unwrap(self), M.unwrap(receiver), options)
  return wrap(value, sets.union(M.type_of(self), sets.Null), source_of(receiver))
end
function methods:at(receiver)
  local input=sets.is(receiver) and M.unwrap(receiver:fact()) or M.unwrap(receiver)
  local value=engine.at(M.unwrap(self),input)
  local result=sets.request('aligned_type',M.type_of(self),nil,{nullable=result_type.is_nullable(engine.state(value).returns)})
  local dtype=sets.from_key(result)
  return wrap(value,dtype,source_of(receiver))
end
function methods:as_type(dtype)
  assert(sets.is(dtype),'as_type expects a dimension')
  local raw=M.unwrap(self)
  local result=sets.request('cast_type',M.type_of(self),dtype,{declared_parent=ds[dtype] and ds[dtype].declared_parent~=nil,target_name=sets.name(dtype)})
  return wrap(engine.dimension_cast(raw,dtype),sets.from_key(result),source_of(self))
end
function methods:get_matrix(context) return M.matrix(self,context) end
function methods:interface(context,options)
  options=options or {}
  context=context or scope.capture()
  local supplied=context
  context={};for k,v in pairs(supplied) do context[k]=v end
  context.values={};for k,v in pairs(supplied.values or {}) do context.values[k]=v end
  context.values.__receiver=self
  context._available=scope.candidates(context)
  if es[self] and es[self].value and engine.state(es[self].value).shape=='struct' then
    local original=engine.invoke(es[self].value,'interface')
    local items={}
    for _,entry in ipairs(original.metrics) do items[#items+1]={name=entry.name,metric=wrap(entry.metric,nil,source_of(self)),description=entry.description,rank=1} end
    return {metrics=items,functions=original.functions,common_functions=original.common_functions}
  end
  local owner=ds[self]
  if owner and owner.group_result then
    local present={};for _,entry in ipairs(context._available) do present[entry.value]=true end
    for _,decl in ipairs(owner.catalog or {}) do local state=es[decl]
      if state and state.result_local and not present[decl] then context._available[#context._available+1]={value=decl,entry=scope.entry(decl),origin='local',rank=100} end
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
      local ok,value=pcall(function() return lookup(self,name) end)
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
  local ok,raw=pcall(M.unwrap,self)
  if not ok or not raw then
    local project=(own and own.project) or require("typeql.project").new()
    raw=engine.literal(project,nil,nil,M.type_of(self))
  end
  local info=es[self] and temporal.info(es[self].type)
  local interface=engine.builtin_interface(raw,{dimension_kind=sets.is(self) and 'dimension' or 'metric',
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
local function operation(receiver,key)
  local raw=M.unwrap(receiver)
  local fn=engine.member(raw,key)
  if type(fn)~='function' then return fn and wrap(fn,nil,source_of(receiver)) or nil end
  return function(first,...)
    local args=table.pack(...)
    if not rawequal(first,receiver) then args=table.pack(first,...) end
    local actual=raw
    if key=='literal' and sets.is(args[2]) and (not ds[args[2]] or sets.subtype(args[2],scalar_literals)) and not rawequal(args[1],M.null) and args[1]~=nil then
      assert(M.accepts_literal(args[2],args[1]),'literal does not belong to '..sets.name(args[2]))
      if temporal.info(args[2]) and temporal.info(args[2]).kind=='instant' then
        local value=engine.scalar_call(engine.invoke(raw,'literal',args[1]),'to_timestamp',types.datetime)
        return wrap(engine.dimension_cast(value,args[2]),args[2],source_of(receiver))
      end
    end
    local input={table.unpack(args,1,args.n)}
    if key=='filter' then
      for i,value in ipairs(input) do
        if M.is_expr(value) and sets.subtype(M.type_of(value),sets.union(sets.Unit,sets.Null)) then
          input[i]=engine.invoke(M.unwrap(value),'is_not_null')
        elseif rawequal(value,M.unit) then input[i]=engine.literal(engine.state(raw).project,true,engine.state(raw).source)
        elseif rawequal(value,M.null) then input[i]=engine.literal(engine.state(raw).project,false,engine.state(raw).source) end
      end
    end
    if key=='literal' and sets.is(args[2]) then input[2]=args[2] end
    local dimension_argument=(key=='literal' or key=='semantic_subtype') and sets.is(input[2]) and input[2] or nil
    if dimension_argument then input[2]=nil end
    local converted=transform(input)
    if dimension_argument then converted[2]=dimension_argument end
    if key=='semantic_subtype' and sets.is(args[2]) then converted[2]=args[2] end
    if key=='literal' and sets.is(args[2]) then converted[2]=args[2] end
    if (key=='eq' or key=='ne' or key=='lt' or key=='lte' or key=='gt' or key=='gte') and args[1]
      and temporal.info(M.type_of(receiver)) and (M.is_expr(args[1]) or M.is_value(args[1]))
      and temporal.info(M.type_of(args[1])) and temporal.info(M.type_of(receiver)).kind=='instant'
      and temporal.info(M.type_of(args[1])).kind=='instant' then
      actual=temporal.instant(raw);converted[1]=temporal.instant(converted[1])
    end
    if key=='select' and type(args[1])=='table' then
      local extra={}
      for _,name in ipairs(args[1]) do
        if not engine.state(raw).field_map[name] then extra[name]=M.unwrap(lookup(receiver,name)) end
      end
      if next(extra) then actual=engine.invoke(raw,'assign',extra) end
    end
    local public={receiver=M.type_of(receiver),name=key,arguments={},precision=key=='round' and args[1] or nil,
      literal_type=key=='literal' and sets.is(args[2]) and args[2] or nil,
      literal_null=key=='literal' and (args[1]==nil or rawequal(args[1],M.null))}
    local function public_argument(value)
      if M.is(value) or facts[value] then public.arguments[#public.arguments+1]={type=M.type_of(value)}
      elseif value==nil or rawequal(value,M.null) then public.arguments[#public.arguments+1]={kind='nil'}
      elseif type(value)=='string' or type(value)=='number' or type(value)=='boolean' then
        public.arguments[#public.arguments+1]={kind=type(value),value=require('typeql.native').scalar(value)}
      end
    end
    if key=='map' then
      for _,name in ipairs(require('typeql.util').sorted_keys(args[1])) do public_argument(args[1][name]) end
      public_argument(args[2] and args[2].default)
    elseif key=='literal' or key=='choose' or key=='coalesce' then
      for i=1,args.n do if not sets.is(args[i]) then public_argument(args[i]) end end
    end
    local result=engine.with_public_operation(public,function() return fn(actual,table.unpack(converted,1,args.n)) end)
    if key=='metrics' and type(result)=='table' then
      local out={}
      for i,entry in pairs(result) do out[i]={entry.name,lookup(receiver,entry.name),entry.description} end
      return fields.new(out)
    end
    if not engine.is_metric(result) then return result end
    if engine.state(result).shape=='row' then
      local J=require('typeql.json')
      local previous=engine.state(raw)
      local public_fields,assigned=J.object(),J.object()
      if key=='assign' or key=='alias' or key=='drop' or key=='rename' or key=='select' then
        for name in pairs(previous.field_map or {}) do public_fields[name]=sets.state(M.type_of(lookup(receiver,name))).key end
        for name in pairs(previous.semantic_fields or {}) do public_fields[name]=sets.state(M.type_of(lookup(receiver,name))).key end
      end
      if key=='assign' or key=='alias' then
        for _,entry in ipairs(fields.new(args[1]):entries()) do
          if M.is(entry.value) then assigned[entry.name]=sets.state(M.type_of(entry.value)).key end
        end
      end
      local conditions=J.array()
      if key=='filter' then for i,condition in ipairs(args) do
        local predicate=es[condition]
        conditions[i]={member_of=predicate and predicate.member_of and sets.state(unview(predicate.member_of)).key,
          same_receiver=predicate and rawequal(predicate.member,receiver) or false}
      end end
      local own=ds[receiver] or {}
      local info=require('typeql.native').request{operation='row_view',receiver=previous.native_id,result=engine.state(result).native_id,
        name=key,receiver_type=sets.state(unview(M.type_of(receiver))).key,row_fields=own.row_fields~=nil,
        public_fields=public_fields,assigned=assigned,rename=key=='rename' and J.object(args[1]) or J.object(),
        drop=key=='drop' and J.array(args[1]) or J.array(),masked=J.object(own.masked_fields or {}),
        imported=own.imported_fields and J.object(own.imported_fields),conditions=conditions}
      local hints={};for name,t in pairs(info.hints) do hints[name]=sets.from_key(t) end
      if info.action=='local' then
        local output=require('typeql.dimensions.schema').inferred(result,nil,M.type_of(receiver),nil,hints,true)
        ds[output].masked_fields=info.masked
        if info.imported~=J.null then ds[output].imported_fields=info.imported end
        return output
      elseif info.action=='inherit' then
        return require('typeql.dimensions.schema').inferred(result,nil,M.type_of(receiver),receiver,hints)
      elseif info.action=='infer' then
        return require('typeql.dimensions.schema').inferred(result)
      end
      sets.decode(info.types)
      local dtype=sets.from_key(info.type)
      local filtered=info.filtered
      local output=view(dtype,result,engine.state(result).project,key=='filter' and receiver or nil)
      if filtered then
        local subset=sets.refine(sets.name(receiver),dtype,{definition=scope.location(),
          identity_key=engine.state(result).native_id})
        sets.state(subset).filtered=true
        ds[subset]=ds[output];ds[subset].type=subset;ds[subset].declared_parent=nil
        if ds[subset].catalog then M.catalog(subset,ds[subset].catalog) end
        output=subset
      end
      ds[output].physical=ds[receiver] and ds[receiver].physical
      return output
    end
    local inferred_public=engine.state(result)._operation_public
    if inferred_public then return wrap(result,inferred_public,source_of(receiver)) end
    return wrap(result,engine.public_type(result,public),source_of(receiver))
  end
end
lookup=function(receiver,key,internal)
  if not internal then
    local path=sets.named_path(M.type_of(receiver),key)
    if path==require('typeql.json').null then path=nil end
    if path then
      local parent=engine.state(M.unwrap(receiver))
      for _,side in ipairs(path) do receiver=lookup(receiver,side,true) end
      local state=es[receiver]
      local raw=engine.state(state.value)
      local formula={}
      for k,v in pairs(raw.formula or raw.expression) do formula[k]=v end
      formula.field_name=key;formula.field_parent=parent.formula or parent.expression
      local extra={};for k,v in pairs(state) do if k~='value' then extra[k]=v end end
      return wrap(engine.with_formula(state.value,formula),state.type,state.source,extra)
    end
  end
  if type(key)=='string' then
    local own=ds[receiver] or es[receiver]
    local field=own and own.value and (engine.state(own.value).field_map or {})[key]
    if not field then local grouped=M.group_key(receiver,key);if grouped then return grouped end end
  end
  if es[receiver] and engine.state(es[receiver].value).shape=='struct' then
    local raw=engine.field(es[receiver].value,key)
    if raw then return wrap(raw,nil,source_of(receiver)) end
  end
  local catalog_method=require("typeql.dimensions.schema").catalog_method(receiver,key)
  if catalog_method then return catalog_method end
  if es[receiver] and (key=='left' or key=='right') then
    local selected=sets.request('component',es[receiver].type,nil,{name=key,internal=internal==true})
    local target=selected~=require('typeql.json').null and sets.from_key(selected) or nil
    if target then
      local representation=target
      local state=es[receiver]
      local raw=state.projection and state.projection[key] or engine.scalar_call(state.value,'tuple_'..key..'_'..types.state(result_type.value_type(representation)).kind,representation)
      local extra={}
      if state.component and ds[state.component] and ds[state.component].operation=='product' then
        local inner=engine.state(backing(state.component)).plan
        extra.projection={};extra.component=ds[state.component][key]
        for name,field in pairs(inner.projections[key]) do extra.projection[name]=state.projection[field] end
      end
      if nullable(state.type) then target=sets.union(target,sets.Null) end
      return wrap(raw,target,state.source,extra)
    end
  end
  local dimension=ds[receiver]
  if dimension and dimension.row_fields then
    if key=='fields' then
      local out={}
      for _,field in ipairs(engine.state(dimension.value).fields_ordered) do
        local name=engine.state(field).name;out[name]=wrap(field,nil,receiver)
      end
      return out
    end
  end
  if dimension and dimension.group_result and engine.state(dimension.value).source.tag=='group' and (key=='left' or key=='right') then
    for _,part in ipairs(M.accessible_types(M.type_of(receiver))) do
      if #part.projection==1 and part.projection[1]==key and sets.state(part.type).tag~='product' then
        return project_receiver(receiver,{key})
      end
    end
  end
  if dimension and dimension.operation then
    if dimension.operation=='product' and (internal or not sets.state(M.type_of(receiver)).fields) and (key=='left' or key=='right') then
      local row=backing(receiver)
      local projection={}
      for name,field in pairs(engine.state(row).plan.projections[key]) do projection[name]=row.fields[field] end
      return wrap(row.fields[key],unview(dimension[key]),receiver,{projection=projection,component=dimension[key]})
    elseif dimension.enumerated and key=='value' and (dimension.literal_identity or 'value')=='value' then
      local row=backing(receiver)
      return wrap(row.fields.value,unview(receiver),receiver)
    end
  end
  if ds[receiver] and ds[receiver].physical then
    local field=ds[receiver].value.fields[key]
    if field~=nil then return wrap(field,nil,receiver) end
  end
  if methods[key] and key~='at' then return methods[key] end
  if M.is_expr(receiver) then local fn=temporal.method(receiver,key);if fn then return fn end end
  if dimension and dimension.imported_fields and not dimension.imported_fields[key] and key~='at' then
    if type(dimension.value[key])=='function' then return operation(receiver,key) end
    error('metric '..tostring(key)..' is not imported in '..sets.name(M.type_of(receiver)),2)
  end
  local namespace_context=scope.capture()
  local row_field=dimension and dimension.row_fields and dimension.value.fields[key]
  for _,ns in ipairs(not row_field and require('typeql.namespaces').selected(namespace_context) or {}) do
    if require('typeql.namespaces').state(ns).name==key then
      return require('typeql.namespaces').bound(ns,function(name)
        local candidate=resolve(receiver,key..'.'..name,namespace_context)
        if candidate then return apply(candidate.value,project_receiver(receiver,candidate.path)) end
        local exported=require('typeql.namespaces').state(ns).values[name]
        if sets.is(exported) then
          return require('typeql.namespaces').bound(ns,function(member)
            local qualified=key..'.'..name..'.'..member
            local field=assert(resolve(receiver,qualified,namespace_context),'no metric '..qualified)
            return apply(field.value,project_receiver(receiver,field.path))
          end,name)
        end
        error('no metric '..key..'.'..name,2)
      end)
    end
  end
  local candidate=resolve(receiver,key,namespace_context,true)
  if candidate and candidate.application then
    local s=es[candidate.value];local raw=M.unwrap(receiver);local root=backing(s.domain)
    local response,preferred=candidate.application.response,candidate.application.preferred
    -- Resolution sees all same-name candidates. Decode the winner with the
    -- same alias ordering as explicit apply, including receiver/domain aliases.
    local _,canonical=application_packet(M.type_of(receiver),unview(s.domain),s.type)
    local resolved=preferred
    preferred=setmetatable({}, {__index=function(_,key)return canonical[key] or resolved[key] end})
    local value=engine.materialize(response,{project=s.project,source=engine.state(raw).source,parents={s.value,raw},_pins={root,s.domain,raw,s.value}},preferred)
    local public=sets.decode(response.public,preferred)
    return wrap(value,sets.from_key(public.returns,public),source_of(receiver),{decl=candidate.value,identity_owner=s.identity and receiver or nil})
  end
  if candidate then return apply(candidate.value,project_receiver(receiver,candidate.path)) end
  local owner=es[receiver] and es[receiver].identity_owner
  if owner and resolve(owner,key,namespace_context) then return lookup(owner,key,internal) end
  if key=='at' then return methods.at end
  if sets.is(receiver) and not ds[receiver] and not owned(receiver) then return nil end
  if dimension and dimension.row_fields then
    local raw=dimension.value.fields[key]
    if raw then
      -- Keep the concrete value when its declaration is outside the imports.
      local dtype
      for _,decl in ipairs(dimension.catalog or {}) do
        if es[decl] and es[decl].name==key then dtype=es[decl].type;break end
      end
      return wrap(raw,dtype,receiver)
    end
  end
  local result=operation(receiver,key)
  if result==nil then error('no metric or operation '..tostring(key)..' in scope for '..sets.name(M.type_of(receiver)),2) end
  return result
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
  for _,side in ipairs(path or {}) do receiver=lookup(receiver,side) end
  return receiver
end
sets.lookup=lookup
sets.apply=function(receiver,arg)
  if M.is_expr(arg) then return M.contains(receiver,arg) end
  return M.contains(receiver,arg)
end
expr_mt.__index=lookup
expr_mt.__tostring=function(x) local s=es[x];return s and (sets.name(s.type)..'['..tostring(s.source)..']') or '<detached metric>' end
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
  return lookup(x,key)
end
decl_mt.__call=apply
decl_mt.__tostring=function(x) return sets.name(es[x].domain)..'.'..es[x].name end
decl_mt.__newindex=expr_mt.__newindex
local function bin(a,b,symbol)
  if M.is(a) and M.is(b) then
    local values=expressions(table.pack(a,b));a,b=values[1],values[2]
  end
  local types,builtins={},{}
  for name,t in pairs(sets) do if sets.is(t) then types[#types+1]=t;builtins[name]=sets.state(t).key end end
  local parents={}
  local function argument(value)
    local t=M.is(value) or M.is_value(value)
    local dtype=t and M.type_of(value) or sets.Number
    types[#types+1]=dtype
    if t then
      local raw=M.unwrap(value);parents[#parents+1]=raw
      return {handle=engine.state(raw).native_id},dtype
    end
    return {kind=type(value),literal=require('typeql.native').scalar(value)},dtype
  end
  local left,at=argument(a);local right,bt=argument(b)
  local semantics,preferred=sets.prepare('temporal_binary',at,bt,{types=types,builtins=builtins,operator=symbol,
    integer=sets.state(sets.Integer).key,left_literal=type(a)=='number' and require('typeql.native').scalar(a) or nil,
    right_literal=type(b)=='number' and require('typeql.native').scalar(b) or nil})
  local response=require('typeql.native').request{operation='metric_binary',semantics=semantics,operator=symbol,left=left,right=right}
  local raw=engine.materialize(response,{project=engine.state(parents[1]).project,
    source=engine.source_from_engine(response.source_metric),parents=parents},preferred)
  return wrap(raw,engine.state(raw).returns,source_of(M.is(a) and a or b))
end

for _,mt in ipairs{expr_mt,decl_mt} do
  mt.__add=function(a,b) return bin(a,b,'+') end
  mt.__sub=function(a,b) return bin(a,b,'-') end
  mt.__mul=function(a,b) return bin(a,b,'*') end
  mt.__div=function(a,b) return bin(a,b,'/') end
  mt.__concat=function(a,b) return bin(a,b,'..') end
  mt.__unm=function(x)
    local info=temporal.info(es[x].type)
    assert(not info or info.kind~='instant','a timestamp cannot be negated')
    return wrap(engine.negate(es[x].value),es[x].type,es[x].source)
  end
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
