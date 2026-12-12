-- Symbolic declarations and file-scope facts recorded by Lua.
local N=require('typeql.native')
local J=require('typeql.json')
local M={}
local records=J.array()
local batch_bytes=0
local seed_builtins=true
local builtins,builtin_bytes
local unbound=setmetatable({}, {__mode='k'})
local revisions=setmetatable({}, {__mode='k'})
local symbols=setmetatable({}, {__mode='k'})
local members=setmetatable({}, {__mode='k'})
local pending_members={}
local products=setmetatable({}, {__mode='k'})
local emit_product
local function emit_member(member)
  if not member.emitted then
    member.emitted=true
    return member.record
  end
end
local function remember(value,ref) symbols[value]=ref end
-- Longest chain of symbolic records ending at each reference (see chain).
local chain_depths={}
local generation=N.reference_generation()
local nominals
local view_ordinals={}
function M.begin_request()
  seed_builtins=true
  view_ordinals={}
  nominals=nil
  pending_members={}
  members=setmetatable({}, {__mode='k'})
  local current=N.reference_generation()
  if current~=generation then
    generation=current;symbols=setmetatable({}, {__mode='k'});revisions=setmetatable({}, {__mode='k'});chain_depths={}
    products=setmetatable({}, {__mode='k'})
  end
end
local token=N.node_reference
local argument,file_scope_context
local function location(value)
  value=value or require('typeql.dimensions.scope').location()
  return {path=value.path,line=value.line}
end
-- The engine uses named MessagePack maps in a 16 MiB frame. Reserve room
-- for the Call envelope. A single record may exceed the 1 MiB batch target.
local frame_bytes=16*1024*1024-512
local batch_target=1024*1024
local header=5
local function exceeded(where)
  where=where or location()
  local message=where.path..':'..where.line..': TypeQL declaration exceeds the byte budget'
  -- Like other failures of the execution contract, this must survive pcall.
  local definitions=package.loaded['typeql.runtime.definitions']
  if definitions then definitions.forbidden=definitions.forbidden or message end
  error(message,0)
end
-- Bound the expanded transport value before mlua copies it. String and
-- container headers use at most five bytes, numeric scalars at most nine.
-- Compute the symbolic chain in the same pass. Reuse both results
-- per table, adding size for each edge but taking only the deepest path.
local function measure(value,seen,where,chain)
  local known=seen[value]
  if known then return known[1],known[2] end
  local bytes,deepest=header,0
  for key,child in next,value do
    if type(key)=='string' then bytes=bytes+header+#key end
    local kind,depth=type(child),0
    if kind=='table' then
      local b,d=measure(child,seen,where,chain)
      bytes=bytes+b;depth=d
    elseif kind=='string' then
      bytes=bytes+header+#child
      if chain then
        depth=chain_depths[child] or chain_depths[child:match('^(.*):%a+$') or ''] or 0
      end
    else
      bytes=bytes+9
    end
    if depth>deepest and key~='location' and key~='scope' then deepest=depth end
    if bytes>frame_bytes then exceeded(where) end
  end
  seen[value]={bytes,deepest}
  return bytes,deepest
end
-- A nominal reference can delay emission. Keep only the size until the
-- immutable record leaves its queue or is dropped with its scope.
local sizes=setmetatable({}, {__mode='k'})
local function emit_record(record)
  local bytes=sizes[record] or measure(record,{},record.location)
  sizes[record]=nil
  if batch_bytes+bytes>batch_target then M.flush() end
  batch_bytes=batch_bytes+bytes
  records[#records+1]=record
  -- Keep the semantic work of one transport request bounded even when a
  -- factory has already populated the graph and the caller adds deep filters.
  if #records>=48 then M.flush() end
end
local function nominal_channel()
  if not nominals then nominals=N.nominal_references(emit_record) end
  return nominals
end
local function append(record)
  if nominals then
    sizes[record]=sizes[record] or measure(record,{},record.location)
    nominals.append(record)
  else emit_record(record) end
end
function M.begin_nominals() return nominal_channel().begin_scope() end
function M.finish_nominals(scope) if nominals then nominals.finish_scope(scope) end end
function M.cancel_nominals(scope) if nominals then nominals.cancel_scope(scope) end end
function M.discard_pending() records=J.array();batch_bytes=0;pending_members={} end
function M.begin_reads()
  local previous=pending_members
  pending_members={}
  return previous
end
function M.finish_reads(previous)
  for _,member in ipairs(pending_members) do
    if member.operands then
      if not member.consumed then emit_product(member) end
    elseif not member.called then
      local record=emit_member(member)
      if record then append(record) end
    end
  end
  pending_members=previous or {}
end
function M.cancel_reads(previous) pending_members=previous end
function M.flush()
  if #records==0 then return end
  local batch,bytes=records,batch_bytes;records=J.array();batch_bytes=0
  local sdk=seed_builtins and builtins or nil;seed_builtins=false
  if sdk and builtin_bytes+bytes>frame_bytes then
    N.emit{operation='module_graph',method='append',records=J.array(),builtins=sdk}
    sdk=nil
  end
  N.emit{operation='module_graph',method='append',records=batch,builtins=sdk}
end
function M.output_reference(value)
  if unbound[value] then unbound[value].referenced=true end
  return M.reference(value)
end
function M.reference(value,slot)
  if value==nil then return nil end
  value=require("typeql.dimensions.core").qualified_receiver(value) or value
  local revision=revisions[value]
  if revision then return revision..(slot and ':'..slot or '') end
  local D=require('typeql.dimensions.core')
  local S=D.sets
  if D.is_expr(value) then
    local state=D.state(value)
    if rawget(state,'name_reference') then return {['$typeql_name']=state.name_reference} end
    if rawget(state,'cell_reference') then return {['$typeql_cell']=state.cell_reference} end
  end
  if S.is(value) then
    local binding=rawget(S.state(value),'name_reference')
    if binding then return {['$typeql_name']=binding} end
    local cell=rawget(S.state(value),'cell_reference')
    if cell then return {['$typeql_cell']=cell} end
  end
  local member=members[value]
  if member then
    local record=emit_member(member)
    if record then append(record) end
  end
  local product=products[value]
  if product then emit_product(product) end
  local symbol=symbols[value]
  if symbol then return symbol..(slot and ':'..slot or '') end
  if S.is(value) then
    local syntax=S.syntax(value)
    if syntax and (slot=='type' or not require('typeql.dimensions.core').stored_owner(value)) then return syntax end
  end
  local where=location()
  error(where.path..':'..where.line..': expected a symbolic TypeQL reference',0)
end
function M.returned_dimension(input,on_call)
  local D=require('typeql.dimensions.core')
  local key=input.Name
  local name=key and (key.kind=='object' or key.kind=='metric') and key.value.name
  if key and key.kind=='project' and key.value.kind=='module_return' then name=key.value.value end
  local value=D.sets.symbol(name or 'Result',nil,on_call)
  local state=D.sets.state(value)
  state.name_reference=input.Name
  state.cell_reference=input.Cell
  D.symbol_dimension(value,{})
  return value
end
function M.returned_object(shape,input)
  if shape=='Dimension' then
    return M.returned_dimension(input)
  end
  local D=require('typeql.dimensions.core')
  local value=D.symbol_expression()
  local state=D.state(value)
  state.name_reference=input.Name;state.cell_reference=input.Cell
  return value
end
-- Static SDK declarations and their size belong to the loaded SDK. Only
-- their first transmission is request-local.
do
  local S=require('typeql.dimensions.set')
  local entries,keys={},J.array()
  for name,value in pairs(S) do if S.is(value) then entries[#entries+1]={name=name,value=value} end end
  table.sort(entries,function(a,b) return a.name<b.name end)
  for i,entry in ipairs(entries) do
    local state=S.state(entry.value)
    keys[i]={input=S.syntax(entry.value),name=state.name or entry.name,definition=state.definition and location(state.definition)}
  end
  builtins,builtin_bytes=keys,measure(keys,{})
end
function M.namespace(value,name,where,borrowed)
  local ref=token();remember(value,ref)
  append{kind='namespace',ref=ref,name=name,location=location(where),borrowed=borrowed}
end
local function dimension_location(value)
  local D=require('typeql.dimensions.core')
  value=D.qualified_receiver(value) or value
  local definition=D.sets.is(value) and D.sets.state(value).definition
  return definition and location(definition) or nil
end
-- Keep sharing only within this snapshot, never across user calls.
local function snapshot()
  return {active={},bytes=0,cycles=0}
end
local function table_column(column,inputs)
  local value=column.value
  return {name=column.name,unused=column.unused or nil,
    expression=column.expression and argument(column.expression,inputs) or nil,
    value=not column.unused and argument(value,inputs) or nil,location=column.location}
end
-- The physical types of t:row, ordered by column name.
local function row_types(row,inputs)
  if row==nil then return nil end
  local names={}
  for name in pairs(row) do names[#names+1]=name end
  table.sort(names)
  local out=J.array()
  for i,name in ipairs(names) do out[i]={name=name,dimension=argument(row[name],inputs)} end
  return out
end
-- The conditions of t:with_inverse, innermost first, or its diagnostic.
local function row_inverse(conditions,inputs)
  if conditions==nil then return nil end
  local out=J.array()
  if require('typeql.util').is_plain(conditions) then
    for i,condition in ipairs(conditions) do out[i]=argument(condition,inputs) end
  else
    out[1]=argument(conditions,inputs)
  end
  return out
end
-- Publishing a local table sends it once, with every column (atomic in Rust).
local function export_table(namespace,ns,name,value,where,destination)
  local T=require('typeql.table')
  local state=T.state(value)
  local valid_name=name and name:match('^[%a_][%w_]*$')~=nil
  if state.failed then
    -- The table already reported its cause; the object forwards it.
    append{kind='export',ref=token(),namespace=destination or assert(symbols[namespace]),
      name=name,location=location(where),value=M.reference(state.failed)}
    return valid_name
  end
  local previous=state.published and T.published_name(state)
  if not previous and valid_name and ns and ns.name then
    state.published={namespace=ns.name,name=name}
  end
  local columns,inputs=J.array(),snapshot()
  for i,column in ipairs(state.columns) do columns[i]=table_column(column,inputs) end
  append{kind='export',ref=token(),namespace=destination or assert(symbols[namespace]),
    name=name,location=location(where),
    table={domain=require('typeql.dimensions.core').is(state.domain) and M.reference(state.domain) or nil,
      storage=state.storage~=nil and argument(state.storage,inputs) or nil,
      catalog=state.catalog~=nil and argument(state.catalog,inputs) or nil,
      columns=columns,row=row_types(state.row,inputs),row_inverse=row_inverse(state.row_inverse,inputs),
      published=previous or nil,scope=file_scope_context()}}
  return valid_name and not previous
end
function M.export(namespace,name,value,where,destination)
  local ns=require('typeql.namespaces').state(namespace)
  name=M.text(name)
  if require('typeql.table').state(value) then
    return export_table(namespace,ns,name,value,where,destination)
  end
  local valid_name=name and name:match('^[%a_][%w_]*$')~=nil
  if value==nil then value=M.literal(value) end
  local valid=require('typeql.dimensions.core').sets.is(value) or type(value)=='function'
  -- Unsupported Lua keys are shape facts, never serialized tables/functions.
  -- Rust validates the write and publishes its diagnostic through this ref.
  local base=valid_name and valid and ns and ns.name and M.bind_virtual(value,ns.name,name,where) or nil
  local D=require('typeql.dimensions.core')
  local is_function=type(value)=='function'
  local callable=ns and ns.name and valid_name and is_function
    and require('typeql.runtime.definitions').declare_namespace_function(ns.name,name,value) or nil
  local missing_source=is_function and not callable
  append{kind='export',ref=token(),namespace=destination or assert(symbols[namespace]),
    name=name,invalid=not valid,callable=callable,callable_without_source=missing_source,
    value=valid_name and valid and type(value)~='function' and M.reference(value) or nil,
    construction=dimension_location(value),location=location(where),
    qualified=D.qualified_receiver(value)~=nil,base_reference=base}
  if base then revisions[value]=nil end
  return valid_name and valid and not missing_source
end

function M.virtual_dimension(...)
  local D=require('typeql.dimensions.core')
  local args=table.pack(...)
  local ref=token();local where=D.scope.location();local value=D.sets.symbol('',where)
  remember(value,ref);D.symbol_dimension(value,{})
  local declaration={ref=ref,location=location(where)}
  declaration.bind=function(namespace,name,export_location)
    D.sets.state(value).name=name
    local parent=args[1]
    append{kind='dimension',ref=ref,namespace=namespace,name=name,arguments=args.n,
      parent=args.n==1 and D.is(parent) and M.reference(parent,'type') or nil,
      parent_location=dimension_location(parent),location=location(export_location)}
  end
  -- An unpublished subset declaration still validates its parent (§4.1).
  if args.n>0 then
    declaration.unpublished=function()
      local parent=args[1]
      return {kind='sdk',name='local_dimension',ref=ref,arguments=args.n,
        parent=args.n==1 and D.is(parent) and M.reference(parent,'type') or nil,location=location(where)}
    end
  end
  unbound[value]=declaration
  nominal_channel().hold(declaration)
  return value
end
function M.bind_virtual(value,namespace,name,where)
  local declaration=unbound[value];if not declaration then return end
  unbound[value]=nil;declaration.bound=true;declaration.bind(namespace,name,where)
  return declaration.ref
end
function M.field_destination(namespace,fields,where)
  local ref=token()
  append{kind="sdk",name="with_fields_in",ref=ref,namespace=symbols[namespace],fields=symbols[fields],location=location(where)}
  return ref
end
function M.namespace_include(namespace,view,where)
  local ns=require('typeql.namespaces').state(namespace)
  append{kind='namespace_include',namespace=ns.name,view=view,location=location(where)}
end
file_scope_context=function()
  -- Caller-supplied display/capture metadata never selects a DSL file scope.
  local actual=require('typeql.dimensions.scope').location('access')
  return {path=actual.path}
end
function M.default_namespace(path,top_level,namespace)
  append{kind="default_namespace",ref=token(),path=path,top_level=top_level,
    namespace=symbols[namespace],location=location()}
end
-- A namespace view is validated once, where it is created (semantics §7.3).
function M.namespace_view(view,consumer,where)
  local at=location(where)
  -- Each module executes once per request, so the ordinal is deterministic.
  local key=tostring(require('typeql.runtime.definitions').executing_module())..'\0'..at.path..':'..at.line
  view_ordinals[key]=(view_ordinals[key] or 0)+1
  append{kind='namespace_view',view=view,consumer=consumer,ordinal=view_ordinals[key],location=at}
end
function M.file_scope(path,imports)
  -- The next use appends to imports. A queued record must keep its size.
  append{kind='file_scope',path=path,scope={imports=table.move(imports,1,#imports,1,J.array())}}
end
-- Longest chain of symbolic records ending at each reference. A chain beyond
-- the formula depth limit stops the module where it is built, before Rust
-- stores the cells of a chain it would reject (review 8, 4.5).
local maximum_depth=N.max_formula_depth
local function chain(fields)
  local bytes,deepest=measure(fields,{},fields.location,true)
  sizes[fields]=bytes
  local depth=deepest+1
  if maximum_depth and depth>maximum_depth then
    local where=fields.location or location()
    error(where.path..":"..where.line..": formula nesting depth exceeds "..maximum_depth,0)
  end
  chain_depths[fields.ref]=depth
end
local function node(kind,fields,dimension_label,on_call)
  local ref=token()
  fields.kind=kind;fields.ref=ref;fields.location=fields.location or location()
  chain(fields)
  local value
  if dimension_label then
    local D=require('typeql.dimensions.core')
    value=D.sets.symbol(dimension_label,fields.location,on_call)
    D.symbol_dimension(value,{})
  else value=require('typeql.dimensions.core').symbol_expression() end
  remember(value,ref);append(fields)
  return value
end
function M.text(value)
  if type(value)=='string' and utf8.len(value,1,-1,false) then return value end
end
-- A partial sum of measure: charge structural headers at each edge and
-- validated string payloads before copying keys. The full record also
-- counts SDK field names, key prefixes, references and scalar contents.
local function charge(state,bytes)
  state.bytes=state.bytes+bytes
  if state.bytes>frame_bytes then exceeded() end
end
argument=function(value,state,depth)
  local D=require('typeql.dimensions.core')
  value=D.qualified_receiver(value) or value
  if D.sets.is(value) then return {reference=D.stored_owner(value) and M.reference(value),dimension=M.reference(value,'type')} end
  if D.is(value) then
    return {reference=M.reference(value)}
  end
  if D.is_value(value) then
    local fact=D.fact_state(value)
    local scalar=fact.unit and {value=J.null,unit=true} or argument(fact.value,state,depth)
    -- A restored fact can wrap a table shared with an untyped argument.
    -- Annotate only this use, keeping the entries immutable and shared.
    if scalar.kind=='table' then scalar={kind='table',entries=scalar.entries} end
    scalar.dtype=not fact.unit and M.reference(fact.type,'type') or nil
    return scalar
  end
  if state then charge(state,header) end
  if value==nil or rawequal(value,J.null) then return {value=J.null} end
  local kind=type(value)
  if M.text(value) or kind=='number' or kind=='boolean' then
    if kind=='string' then
      if state then charge(state,#value) elseif #value>frame_bytes then exceeded() end
    end
    return {value=N.scalar(value)}
  end
  if require('typeql.util').is_plain(value) then
    if not state then state=snapshot();charge(state,header) end
    depth=depth or 0
    -- Each nested argument consumes two transport levels. Leave room for the packet.
    if state.active[value] then state.cycles=state.cycles+1;return {kind='unsupported'} end
    if depth==60 then return {kind='unsupported'} end
    -- util.is_plain also accepts a protected registry name that user
    -- code can imitate. Its __pairs can mutate any earlier snapshot.
    if getmetatable(value)=='TypeQL registry' then state.dynamic=true end
    local level=state[depth]
    if not level then level={};state[depth]=level end
    local cached=not state.dynamic and level[value]
    if cached then
      charge(state,cached.bytes)
      return cached.syntax
    end
    local bytes,cycles=state.bytes,state.cycles
    charge(state,4*header) -- kind, "table", entries and the entries object
    state.active[value]=true
    local entries=J.object()
    local other=0
    for name,child in pairs(value) do
      charge(state,header)
      local key
      if M.text(name) then charge(state,#name);key='s:'..name
      elseif math.type(name)=='integer' and name>0 then key='n:'..name
      else other=other+1;key='x:'..other end
      entries[key]=argument(child,state,depth+1)
    end
    state.active[value]=nil
    local syntax={kind='table',entries=entries}
    -- A cycle cut depends on the active path. Never reuse that answer
    -- from a different root. Depth also affects the transport shape.
    if not state.dynamic and cycles==state.cycles then
      level[value]={bytes=state.bytes-bytes,syntax=syntax}
    end
    return syntax
  end
  return {kind='unsupported'}
end
local function publication_namespace(namespace)
  local state=require('typeql.namespaces').state(namespace)
  return state and state.name
end
function M.declare(domain,name,returns,options,namespace,site,qualified)
  local D=require('typeql.dimensions.core')
  local value=D.symbol_declaration{domain=domain,name=name}
  local ref=token();remember(value,ref)
  append{kind='field',ref=ref,namespace=publication_namespace(namespace),qualified=qualified,
    access_path=site.scope.path,domain=M.reference(domain),name=M.text(name) or '',
    returns=D.sets.is(returns) and M.reference(returns,'type') or nil,
    domain_location=dimension_location(domain),location=site.location,options=argument(options)}
  return value
end
function M.publish_metric(domain,name,value,namespace,path,qualified)
  local D=require('typeql.dimensions.core')
  local expression=D.expression(value)
  local ref=token()
  append{kind='formula',ref=ref,namespace=publication_namespace(namespace),qualified=qualified,
    access_path=path,domain=M.reference(domain),name=M.text(name) or '',
    formula={reference=M.reference(expression)},location=location(),
    construction=dimension_location(domain)}
  revisions[domain]=ref..':receiver'
end
function M.unknown_api(key)
  return node('sdk',{name='unknown_api',member=M.text(key) or '<invalid key>'},'Invalid API',function(self) return self end)
end
function M.invalid(message,where)
  return node('sdk',{name='invalid',message=message,location=where})
end
function M.literal(value)
  return node('sdk',{name='literal',value=argument(value)})
end
function M.value(dtype,value)
  local scalar=argument(value)
  local expression=node('sdk',{name='value',dimension=argument(dtype),value=scalar})
  local D=require('typeql.dimensions.core')
  if D.sets.is(dtype) and scalar.value~=nil then
    local previous=D.fact_state(value)
    if previous and not previous.unit then value=previous.value end
    if rawequal(value,J.null) then value=nil end
    return D.typed_fact(dtype,value,expression)
  end
  return expression
end
-- row.COL of a table storing `domain`: the value of physical column COL.
function M.row_column(domain,name,dtype,optional)
  return node('sdk',{name='row_column',domain=M.reference(domain),column=name,
    dimension=dtype~=nil and argument(dtype) or nil,optional=optional or nil})
end
function M.duration(unit,value)
  return node('sdk',{name='duration',unit=unit,value=argument(value)})
end
local function qualified_scope(value,path)
  local D=require('typeql.dimensions.core')
  local context=path and {path=path} or file_scope_context()
  local namespace=D.qualified_namespace(value)
  if namespace then
    local state=require('typeql.namespaces').state(namespace)
    context.namespace=state.namespace or state.name;context.views=state.views
  end
  return context
end
-- D:materialized_as{...} and tq.catalog{...} return a local table; nothing is
-- sent before a namespace publishes it.
function M.materialized_as(dimension,storage,site)
  if require('typeql.dimensions.core').qualified_receiver(dimension) then
    return M.invalid('materialized_as вызывается на самом dimension: колонки читают метрики области файла, with_namespace не нужен',site.location)
  end
  return require('typeql.table').materialized(dimension,storage,site)
end
function M.catalog(options)
  return require('typeql.table').catalog(options,location())
end
-- D:from{tables}: the list of published tables is the whole argument.
function M.from(target,site,tables,...)
  local T=require('typeql.table')
  local fail=function(message) M.invalid(message,site.location);return target end
  local builder='from принимает только список опубликованных таблиц; builder и опции не поддерживаются'
  if select('#',...)>0 or type(tables)=='function' then return fail(builder) end
  if not require('typeql.util').is_plain(tables) or T.state(tables) then
    return fail('from ожидает непустой список опубликованных таблиц')
  end
  if #tables==0 then return fail('from ожидает непустой список опубликованных таблиц') end
  local count=0
  for _ in pairs(tables) do count=count+1 end
  -- Keys besides the list positions are options.
  if count~=#tables then return fail(builder) end
  local references=J.array()
  for i=1,#tables do
    local value=tables[i]
    local state=T.state(value)
    if state and not state.published then
      return fail('from принимает только опубликованные таблицы; опубликуйте таблицу присваиванием в namespace')
    end
    if state then
      value=M.returned_dimension({Name={kind='object',value=state.published}})
    end
    if type(value)=='function' then value=nil end
    references[i]=require('typeql.dimensions.core').is(value) and M.reference(value) or J.null
  end
  append{kind='sdk',name='binding_from',ref=token(),target=M.reference(target),
    target_scope=qualified_scope(target,site.scope.path),tables=references,location=site.location}
  return target
end
-- expr:with_inverse(f): f receives the symbolic result and returns the
-- input expression. Both are ordinary calls; Rust checks and keeps them.
function M.with_inverse(value,site,dimension,inverse,extra)
  if dimension then return M.invalid('with_inverse expects a metric formula; use t:with_inverse on a table',site.location) end
  if type(inverse)~='function' or extra>0 then
    return M.invalid('expr:with_inverse ожидает одну функцию function(v) return ... end',site.location)
  end
  local parameter=node('call',{callee=M.reference(value),method='inverse_value',arguments=J.array(),location=site.location})
  local body=inverse(parameter)
  if body==nil then
    return M.invalid('expr:with_inverse: функция вернула nil; она должна вернуть выражение для входа формулы',site.location)
  end
  return node('call',{callee=M.reference(value),method='with_inverse',arguments=J.array{argument(body)},location=site.location})
end
local function arguments(args)
  local values,state=J.array(),snapshot()
  for i=1,args.n do values[i]=argument(args[i],state) end
  return values
end
function M.tuple(...)
  local values=arguments(table.pack(...))
  return node('sdk',{name='tuple',values=values,scope=file_scope_context()})
end
-- Send deferred multiplications as syntax groups in child-first order.
-- Each group keeps its immediate operands and can be referenced more than once.
emit_product=function(product)
  if product.emitted then return end
  product.emitted=true
  local stack={{product,false}}
  local groups,indices=J.array(),{}
  while #stack>0 do
    local entry,visited=table.unpack(table.remove(stack))
    if not indices[entry] then
      if visited then
        local operands=J.array()
        for i,operand in ipairs(entry.operands) do
          operands[i]=operand.operands and {group=indices[operand]} or operand
        end
        indices[entry]=#groups
        groups[#groups+1]=operands
      else
        stack[#stack+1]={entry,true}
        for i=#entry.operands,1,-1 do
          local operand=entry.operands[i]
          if operand.operands and not indices[operand] then stack[#stack+1]={operand,false} end
        end
      end
    end
  end
  local record={kind='sdk',name='positional_product',ref=product.ref,
    groups=groups,location=product.location}
  chain(record)
  append(record)
end
function M.positional_product(...)
  local D=require('typeql.dimensions.core')
  local args=table.pack(...)
  if args.n<2 then
    return node('sdk',{name='positional_product',groups=J.array{J.array()}},'Result')
  end
  local where=location()
  local operands,inputs={},snapshot()
  for i=1,args.n do
    local arg=args[i]
    local product=products[arg]
    if product and not product.emitted and not revisions[arg] then
      product.consumed=true
      operands[i]=product
    else
      operands[i]=argument(arg,inputs)
    end
  end
  local ref=token()
  local value=D.sets.symbol('Result',where)
  D.symbol_dimension(value,{})
  local product={ref=ref,location=where,operands=operands}
  products[value]=product
  pending_members[#pending_members+1]=product
  remember(value,ref)
  return value
end
function M.index(receiver,index)
  local D=require('typeql.dimensions.core')
  if not (D.is(receiver) or D.is_value(receiver)) then return receiver[index] end
  if math.type(index)~='integer' then return M.invalid('a tuple position requires an integer literal') end
  local input=D.is_value(receiver) and D.expression(receiver) or receiver
  return node('sdk',{name='position',receiver=M.reference(input),index=index})
end
function M.named_product(fields)
  return node('sdk',{name='named_product',fields=argument(fields)},'Result')
end
function M.image(value,site,dimension,...)
  local args=table.pack(...)
  local names=args.n>0 and argument(args[1]) or nil
  local image=node('sdk',{name='image',value=M.reference(value),
    names=names,argument_count=args.n,
    location=site.location},dimension and 'Result')
  return image
end
function M.witness(value)
  local syntax=argument(value)
  measure(syntax,{})
  local form=N.witness_form(syntax)
  if form=='unit' then return require('typeql.dimensions.core').unit end
  if form=='null' then return nil end
  return node('sdk',{name='witness',value=syntax})
end
function M.union(values)
  return node('sdk',{name='one_of',alternatives=argument(values)},'Union')
end
local function defer(receiver,record,invoke)
  record.ref=token()
  record.location=record.location or location()
  chain(record)
  local value=require('typeql.dimensions.core').symbol_expression()
  local member={receiver=receiver,record=record,invoke=invoke}
  remember(value,record.ref)
  members[value]=member
  pending_members[#pending_members+1]=member
  return value
end
function M.invalid_read(receiver,method,message)
  if not method then return M.invalid(message) end
  return defer(receiver,{kind='sdk',name='invalid',message=message},method)
end
function M.member(receiver,name,namespace)
  -- A symbolic read is never nil, so `ipairs(Dimension)` would never end.
  if type(name)=='number' then
    local where=location()
    error(where.path..':'..where.line..': TypeQL objects cannot be indexed by a number; read a metric as x.name',0)
  end
  if not M.text(name) then return M.invalid('metric name must be a string') end
  if name:match('^[0-9]+$') then return M.invalid('a tuple position requires an integer literal') end
  local D=require('typeql.dimensions.core')
  local context=file_scope_context()
  if namespace then context.namespace=namespace.namespace or namespace.name;context.views=namespace.views end
  local input=D.is_value(receiver) and D.expression(receiver) or receiver
  return defer(receiver,{kind='member',receiver=M.reference(input),name=name,scope=context})
end
function M.binary(left,right,operator)
  return node('binary',{left=argument(left),right=argument(right),operator=operator})
end
function M.unary(value,operator)
  return node('unary',{value=argument(value),operator=operator})
end
function M.set_operation(operator,left,right)
  return node('sdk',{name='set_operation',operator=operator,left=argument(left),right=argument(right)},'Result')
end
function M.text_parse(...)
  local target=...
  return node('sdk',{name='text_parse',target=argument(target),argument_count=select('#',...)},'String')
end
function M.length(kind) return node('sdk',{name='length',symbol_kind=kind}) end
function M.unsupported_operator(operator)
  return node('sdk',{name='unsupported_operator',operator=operator})
end
-- Only a syntactic dot read can escape into a later call with the same
-- receiver. Keep the original value, including ordinary Lua functions.
function M.dot_read(value)
  local member=members[value]
  if member then member.dot=true end
  return value
end
function M.call(value,...)
  local args=table.pack(...)
  local member=members[value]
  if member then
    if not member.dot and rawequal(args[1],member.receiver) then
      member.called=true
      if member.invoke then return member.invoke(table.unpack(args,1,args.n)) end
      return require('typeql.dimensions.core').invoke_method(member.receiver,member.record,table.pack(table.unpack(args,2,args.n)))
    end
  end
  local inputs=arguments(args)
  return node('call',{callee=M.reference(value),arguments=inputs})
end
function M.builtin(value,site,values,dimension)
  local inputs=arguments(values)
  return node('call',{callee=M.reference(value),method=site.name,arguments=inputs,
    location=site.location},dimension and 'Result')
end
return M
