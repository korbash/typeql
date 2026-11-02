-- Native schema construction. Dimensions and declarations exist before SQL
-- lowering; the row engine is used only to build executable query plans.
local core=require('typeql.dimensions.core')
local S=core.sets
local E=require('typeql.metric')
local T=require('typeql.types')
local F=require('typeql.fields')
local C=require('typeql.contract')
local refs=require('typeql.model_reference')
local M={}
local catalogues=setmetatable({},{__mode='k'})
local serial=0
function M.returns(dtype,options)
  if type(options)=='string' then options={doc=options} end
  local spec={};for k,v in pairs(options or {}) do spec[k]=v end
  spec.definition=core.scope.location()
  return C.metric(dtype,spec)
end
local function sorted(map)
  local names={};for name in pairs(map) do names[#names+1]=name end;table.sort(names);return names
end
-- A finite scalar dimension is already its own source. Give the row sum an
-- identity projection and its inferred properties without a second declaration
-- or a user-maintained lookup catalog.
local function sum_alternative(p,d)
  local row=core.backing(d)
  if refs.type_of(row) then return row end
  if core.state(d).sum_alternative then return core.state(d).sum_alternative end
  local relations={}
  for _,decl in ipairs(core.state(d).catalog or {}) do
    if core.is_expr(decl) and core.state(decl).name~='id' then
      local s=core.state(decl)
      relations[s.name]=C.declare(s.type,{doc=s.doc})
    end
  end
  local fact=core.unwrap(d:fact())
  local reference=E.state(fact).type
  T.state(reference).project=p
  for name,contract in pairs(relations) do
    if not T.property(reference,name) then T.add_property(reference,name,C.new(reference,name,contract)) end
  end
  local columns={{'id',fact:as_type(reference)}}
  for _,decl in ipairs(core.state(d).catalog or {}) do
    if core.is_expr(decl) and core.state(decl).name~='id' then
      local s=core.state(decl)
      columns[#columns+1]={s.name,core.unwrap(core.apply(decl,d)):as_type(s.type)}
    end
  end
  row=E.derive_model(row,F.new(columns))
  E.register_base_model(row,reference)
  core.state(d).sum_alternative=row
  return row
end
local function declarations(p,d,row,identity,previous,hints,reuse,local_metrics)
  local inherited={}
  for _,decl in ipairs(previous and core.state(previous).catalog or {}) do
    if core.is_expr(decl) then inherited[core.state(decl).name]=decl end
  end
  local catalog={d}
  local entries={}
  for _,field in ipairs(E.state(row).fields_ordered) do entries[E.state(field).name]=field end
  for name,field in pairs(E.state(row).semantic_fields or {}) do entries[name]=field end
  for _,name in ipairs(sorted(entries)) do
    local field=entries[name]
    local f=E.state(field)
    local existing=(reuse or {})[name] or inherited[name]
    if existing and not (reuse and reuse[name]) and core.state(existing).doc~=f.doc then existing=nil end
    catalog[#catalog+1]=existing or core.attach_declaration(p,d,name,(hints and hints[name]) or (f.returns and f.returns) or S.any,field,
      {identity=name==identity,unique=f.unique,doc=f.doc,formula=(E.state(row).semantic_fields or {})[name]~=nil,result_local=local_metrics})
  end
  core.catalog(d,catalog)
  return d
end
function M.inferred(row,name,dtype,previous,hints,local_metrics,reuse)
  if not E.is_metric(row) then return row end
  local s=E.state(row)
  if s.shape~='row' then return core.wrap(row) end
  serial=serial+1
  local grouping=core.group_domain(s.plan or s.source)
  if grouping and s.source and s.source.tag=='group' then
    for _,field in ipairs(s.fields_ordered or {}) do
      local f=E.state(field)
      local index=(s.source.key_names or {})[f.name] or tonumber(f.name:match('^_(%d+)$'))
      if index then
        local key=s.source.dimensions[index]
        assert(key and E.expression_key(f.expression)==E.expression_key(E.state(key).expression),
          'group key conflicts with result field '..f.name)
      end
    end
  end
  dtype=dtype or grouping
  local d=dtype and S.alias(dtype,name or S.name(dtype),core.scope.location()) or S.base(name or s.name or ('Result'..serial),{definition=core.scope.location(),description=s.doc})
  S.state(d).description=s.doc or S.state(d).description
  if not dtype and s.plan then
    if core.source_dimension(row) then row=E.fact_dimension(row,S.state(d).key)
    else
      s.plan.fact_domain=S.state(d).key
      require('typeql.ast').update_plan(s.plan)
    end
  end
  core.attach_source(s.project,d,row)
  declarations(s.project,d,row,nil,previous,hints,reuse,grouping~=nil or local_metrics)
  if previous then
    core.state(d).declared_parent=core.state(previous).declared_parent
    core.state(d).masked_fields=core.state(previous).masked_fields
    if core.state(previous).imported_fields then
      local imported={}
      for _,field in ipairs(s.fields_ordered) do imported[E.state(field).name]=true end
      core.state(d).imported_fields=imported
    end
  end
  if grouping then
    core.state(d).group_result=true
  end
  if grouping or local_metrics then
    -- Query results and row views can expose different metrics on the same facts.
    -- Their inferred fields belong to that interface, not every such fact.
    local inherited={}
    for decl in pairs(previous and core.state(previous).catalog_members or {}) do inherited[decl]=true end
    for _,decl in pairs(reuse or {}) do inherited[decl]=true end
    for _,decl in ipairs(core.state(d).catalog) do
      if core.is_expr(decl) and not inherited[decl] then core.state(decl).result_local=true end
    end
  end
  return core.row_fields(d)
end
function M.metrics(p,d,spec)
  local row=core.backing(d)
  local catalog=core.state(d).catalog or {d}
  for _,name in ipairs(sorted(spec)) do
    local c=spec[name];assert(C.is_field(c),'expected metric contract '..name)
    local returns=c.returns
    local source_type=refs.type_of(row)
    if source_type and not T.property(source_type,name) then
      T.add_property(source_type,name,C.new(source_type,name,c))
    end
    local raw=row.fields[name]
    if not raw then
      if E.state(row).plan.tag=='model' then raw=E.declare_field(row,name,returns,{unique=c.unique,doc=c.doc,unused=c.unused})
      else raw=row.fields.id[name] end
    end
    -- A sum may already infer this metric from its alternatives.
    for i=#catalog,1,-1 do
      if core.is_expr(catalog[i]) and core.state(catalog[i]).name==name then table.remove(catalog,i) end
    end
    catalog[#catalog+1]=core.attach_declaration(p,d,name,c.returns,raw,{unique=c.unique,doc=c.doc,definition=c.definition})
  end
  core.catalog(d,catalog)
  return d
end
-- Imports are an explicit interface over the same facts, not new nominal types.
-- Nested lists let regular Lua modules compose reusable metric bundles.
function M.import(d, specification)
  if specification==nil then return d end
  assert(type(specification)=='table','import expects a list of metric names or imported lists')
  local names,seen,visiting,hints,reuse,restricted={},{},{},{},{},{}
  local function collect(list)
    assert(not visiting[list],'cyclic metric import')
    visiting[list]=true
    for key in pairs(list) do
      assert(type(key)=='number' and key>=1 and key<=#list and key%1==0,'import expects an array')
    end
    for _,item in ipairs(list) do
      if type(item)=='table' and not core.is(item) then collect(item)
      else
        assert(type(item)=='string','import expects metric names or imported lists')
        if not seen[item] then
          local value=d[item]
          assert(core.is_expr(value),'unknown imported metric '..item)
          hints[item]=core.type_of(value)
          local decl=core.state(value).decl
          -- A metric inherited from a wider domain must keep this view's
          -- narrowed domain (e.g. User.is_bot inherited from UserOrBot).
          if decl and S.equal(core.type_of(d),core.type_of(core.state(decl).domain)) then reuse[item]=decl end
          if decl and not core.state(decl).result_local
            and S.subtype(core.type_of(d),core.type_of(core.state(decl).domain)) then
            restricted[item]={declaration=decl,value=core.unwrap(value)}
          end
          seen[item]=true;names[#names+1]=item
        end
      end
    end
    visiting[list]=nil
  end
  collect(specification)
  -- select lowers only the exported columns, preserving bag multiplicity.
  local result=M.inferred(core.unwrap(d:select(names)),S.name(d),core.type_of(d),d,hints,true,reuse)
  for _,decl in ipairs(core.state(result).catalog) do
    if core.is_expr(decl) and restricted[core.state(decl).name] then
      local state=core.state(decl)
      state.result_local=false
      -- Narrowing a computed metric keeps it computed. A projected import
      -- has no physical relation type to resolve as a stored property.
      local original=restricted[state.name]
      if decl~=original.declaration and core.state(original.declaration).formula then
        state.formula=true
        state.value=original.value
        state.domain=d
        state.source=d
        core.declaration_changed(decl)
      end
    end
  end
  core.state(result).imported_fields=seen
  return result
end
-- Alternatives describe correlations between source metrics. They constrain
-- valid source rows; formulas infer their results from every alternative.
local function variants(d, specification)
  if not specification then return end
  assert(#specification > 0, 'dimension variants must be non-empty')
  local packet, types = require('typeql.json').array(), {}
  for i, alternative in ipairs(specification) do
    packet[i] = require('typeql.json').object()
    for name, value in pairs(alternative) do
      local declared = core.type_of(d[name])
      local dtype = S.is(value) and value or S.literal(value, ({string=S.String, number=S.Number, boolean=S.Bool})[type(value)])
      assert(S.subtype(dtype, declared), 'variant is outside metric contract '..name)
      types[#types+1] = dtype
      packet[i][name] = S.state(dtype).key
    end
  end
  local semantics = S.prepare('scalar_result', S.Unit, nil, {types=types})
  require('typeql.native').request {operation='catalog', method='variants',
    plan=E.state(core.backing(d)).plan.id, variants=packet, nodes=semantics.nodes}
end
function M.dimension(p,spec)
  assert(spec.relations==nil and spec.fields==nil,'dimension declarations use metrics')
  local d,row
  if spec.parent then
    assert(S.is(spec.parent) and spec.identity and not spec.one_of,
      'a dimension parent requires an identity and cannot be combined with one_of')
    assert(core.state(spec.parent).project==p, 'dimension parent must belong to the same project')
    assert(T.state(spec.identity).kind==T.state(spec.parent).kind,
      'child and parent must use the same identity representation')
  end
  if spec.one_of and not S.is(spec.one_of[1]) then
    assert(not spec.identity,'literal one_of infers its representation; omit identity')
    assert(not spec.metrics and not spec.relations,'literal one_of does not accept metrics or relations')
    local primitive={string=S.String,number=S.Number,boolean=S.Bool}
    local json=require('typeql.json')
    local native=require('typeql.native')
    local function data(value)
      if type(value)=='table' then local out={};for key,child in pairs(value) do out[key]=data(child) end;return out end
      return native.scalar(value)
    end
    local entries=json.array();for i,entry in ipairs(spec.one_of) do entries[i]=data(entry) end
    local plan=native.request{operation='finite',method='enumeration',entries=entries}
    local values,identity_name,kind=plan.values,plan.identity,primitive[plan.kind]
    d=core.values(p,spec.name,kind,values,identity_name)
    S.state(d).description=spec.doc
    S.state(d).literal_variants=plan.variants
    local catalog={d}
    if identity_name=='id' then
      catalog[#catalog+1]=core.attach_declaration(p,d,'id',kind,core.backing(d).fields.id,{identity=true,unique=true})
    end
    for _,attribute in ipairs(plan.attributes) do
      local name=attribute.name
      attribute.type=primitive[attribute.kind]
      attribute.values={}
      for _,entry in ipairs(attribute.entries) do attribute.values[entry.input]=entry.value end
      -- All inputs on this domain are enumerated. An exhaustive map can use
      -- its last value as ELSE; application outside the domain is null-guarded.
      local input=core.backing(d).fields[identity_name]
      local raw=input:literal(attribute.values[values[#values]],attribute.type)
      for i=#values-1,1,-1 do
        raw=input:eq(values[i]):choose(input:literal(attribute.values[values[i]],attribute.type),raw)
      end
      local returns=S.empty
      for _,value in pairs(attribute.values) do returns=S.union(returns,S.literal(value,attribute.type)) end
      if not attribute.complete then returns=S.union(returns,S.Null) end
      raw=E.dimension_cast(raw,returns)
      catalog[#catalog+1]=core.attach_declaration(p,d,name,returns,raw,{formula=true})
    end
    core.catalog(d,catalog)
    return M.import(d,spec.import)
  end
  if spec.identity or spec.one_of then
    local relations={}
    for name,c in pairs(spec.metrics or {}) do relations[name]=c end
    if spec.one_of then
      d=S.empty
      for _,part in ipairs(spec.one_of) do d=S.union(d,part) end
      d=S.alias(d,spec.name,core.scope.location())
    elseif spec.parent then d=S.refine(spec.name,spec.parent,{definition=core.scope.location(),description=spec.doc})
    else d=S.base(spec.name,{definition=core.scope.location(),description=spec.doc}) end
    local alternatives
    if spec.one_of then
      alternatives={}
      for i,v in ipairs(spec.one_of) do alternatives[i]=sum_alternative(p,v) end
    end
    row=p:_base{name=spec.name,dimension=d,identity=spec.identity and spec.identity,
      one_of=alternatives,metrics=relations,doc=spec.doc}
    core.attach_source(p,d,row)
    if spec.parent then core.state(d).declared_parent=spec.parent end
    local reuse={}
    if spec.one_of then
      local origins={}
      for _,part in ipairs(spec.one_of) do
        for _,decl in ipairs(core.state(part).catalog or {}) do
          if core.is_expr(decl) then
            local name=core.state(decl).name
            origins[name]=origins[name] or {}
            origins[name][decl]=true
          end
        end
      end
      for name,alternatives in pairs(origins) do
        local first=next(alternatives)
        -- Keep the original declaration's domain, including through nested
        -- sums. Application adds Null on branches outside that domain.
        if name~='id' and first and not next(alternatives,first)
          and not (spec.metrics or {})[name] then
          reuse[name]=first
        end
      end
    end
    declarations(p,d,row,'id',nil,nil,reuse)
    core.state(d).lifted_fields=reuse
  else
    d=S.base(spec.name,{definition=core.scope.location(),description=spec.doc})
    local metrics={}
    for name,c in pairs(spec.metrics or {}) do metrics[name]=c end
    row=E.model(p,{name=spec.name,metrics=metrics,doc=spec.doc})
    E.state(row).plan.fact_domain=S.state(d).key
    require('typeql.ast').update_plan(E.state(row).plan)
    core.attach_source(p,d,row)
    declarations(p,d,row)
  end
  variants(d, spec.variants)
  return M.import(core.row_fields(d),spec.import)
end
function M.derive(p,spec)
  assert(spec.relations==nil and spec.fields==nil,'derive declarations use metrics')
  if spec.relation then
    local d=spec.relation
    return M.import(M.inferred(core.backing(d):named(spec.name),spec.name),spec.import)
  end
  local metrics=spec.metrics
  if core.is(metrics) then
    return M.import(M.inferred(core.unwrap(metrics):named(spec.name,spec.doc),spec.name),spec.import)
  end
  local any_formula=spec.source~=nil
  for _,value in pairs(metrics or {}) do if not C.is_field(value) then any_formula=true end end
  if not any_formula then return M.dimension(p,spec) end
  local converted={}
  for name,value in pairs(metrics or {}) do
    converted[name]=C.is_field(value) and value or core.unwrap(core.expression(value))
  end
  return M.import(M.inferred(E.model(p,{name=spec.name,metrics=converted,doc=spec.doc,
    source=spec.source and core.unwrap(spec.source)}),spec.name),spec.import)
end
function M.catalog(p,spec)
  assert(spec.relations==nil and spec.fields==nil,'catalog declarations use metrics')
  local J=require('typeql.json')
  local schema,fields,values,builtins={},J.array(),{},J.object()
  for name,t in pairs(S) do if S.is(t) then values[#values+1]=t;builtins[name]=S.state(t).key end end
  for _,name in ipairs(sorted(spec.metrics)) do
    local c=spec.metrics[name];assert(C.is_field(c),'expected metric contract '..name)
    values[#values+1]=c.returns
    fields[#fields+1]={name=name,type=S.state(c.returns).key}
    schema[#schema+1]={name=name,type=c.type,returns=c.returns,unique=c.unique,doc=c.doc}
  end
  S.request('catalog_validate',nil,nil,{types=values,fields=fields,rows=J.array(spec.rows),
    builtins=builtins})
  local row=E.value_rows(p,spec.name,schema,spec.rows)
  local d=M.inferred(row,spec.name)
  catalogues[d]={plan=E.state(row).plan.id,key=spec.key}
  return d
end
function M.catalog_method(d,key)
  local c=catalogues[d];if not c then return nil end
  local native,J=require('typeql.native'),require('typeql.json')
  if key=='value' then return function(_,match,name)
    local value=native.request{operation='finite',method='catalog_value',plan=c.plan,key=c.key,value=match,field=name or c.key}
    if value~=J.null then return value end
  end end
  if key=='values' then return function(_,name)
    local values=native.request{operation='finite',method='catalog_values',plan=c.plan,field=name or c.key}
    local out={};for _,value in ipairs(values) do if value~=J.null then out[#out+1]=value end end;return out
  end end
  if key=='map' then return function(_,from,to)
    local entries=native.request{operation='finite',method='catalog_map',plan=c.plan,from=from,to=to}
    local out={};for _,entry in ipairs(entries) do if entry.value~=J.null then out[entry.key]=entry.value end end;return out
  end end
end
function M.union(values,options)
  local raw,dtype={},S.empty
  for i,v in ipairs(values) do
    assert(S.is(v),'one_of expects dimensions')
    raw[i]=core.unwrap(v)
    if not E.state(raw[i]).plan then
      raw[i]=E.result_model(raw[i])
      E.state(raw[i]).plan.fact_domain=S.state(core.type_of(v)).key
      require('typeql.ast').update_plan(E.state(raw[i]).plan)
    end
    dtype=S.union(dtype,core.type_of(v))
  end
  local row=E.one_of(raw,options)
  local hints={}
  for name in pairs(E.state(row).field_map or {}) do
    local returns=S.empty
    for _,branch in ipairs(values) do
      local field=(E.state(core.unwrap(branch)).field_map or {})[name]
      local value=field and branch[name]
      assert(not field or core.is(value),'cannot resolve union field '..name..' in '..S.name(branch)..': '..tostring(value))
      returns=S.union(returns,field and core.type_of(value) or S.Null)
    end
    hints[name]=returns
  end
  local result=M.inferred(row,options and options.name,S.alias(dtype,options and options.name or 'Union'),nil,hints,true)
  local masked={}
  for _,branch in ipairs(values) do
    for name in pairs(core.state(branch).masked_fields or {}) do
      if not E.state(row).field_map[name] then masked[name]=true end
    end
  end
  core.state(result).masked_fields=masked
  return M.import(result,options and options.import)
end
function M.result(description,columns)
  local anchor
  for _,entry in ipairs(F.new(columns):entries()) do
    local raw=core.unwrap(entry.value)
    if E.is_metric(raw) and E.state(raw).source.tag~='unit' then
      assert(not anchor or E.compatible_source(anchor,raw),
        'result fields must have the same source: '..entry.name..'; use values._1 or values:keys{date=1}')
      anchor=anchor or raw
    end
  end
  local hints={}
  for _,entry in ipairs(F.new(columns):entries()) do hints[entry.name]=core.type_of(core.expression(entry.value)) end
  return M.inferred(E.result(description,core.transform(columns)),nil,nil,nil,hints)
end
function M.unused(dtype,options)
  options=options or {};options.unused=true;return M.returns(dtype,options)
end
return M
