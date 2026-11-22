-- Symbolic declarations and file-scope facts recorded by Lua.
local N=require('typeql.native')
local J=require('typeql.json')
local M={}
local records=J.array()
local seed_builtins=true
local builtins
local unbound=setmetatable({}, {__mode='k'})
local prepared=setmetatable({}, {__mode='k'})
function M.is_prepared(value) return prepared[value]==true end
local symbols=setmetatable({}, {__mode='k'})
local members=setmetatable({}, {__mode='k'})
local pending_members={}
local function emit_member(member)
  if not member.emitted then
    member.emitted=true
    return member.record
  end
end
local function remember(value,ref) symbols[value]=ref end
local generation=N.reference_generation()
local nominals
function M.begin_request()
  seed_builtins=true
  nominals=nil
  pending_members={}
  members=setmetatable({}, {__mode='k'})
  local current=N.reference_generation()
  if current~=generation then generation=current;symbols=setmetatable({}, {__mode='k'}) end
end
local token=N.node_reference
local function location(value)
  value=value or require('typeql.dimensions.scope').location()
  return {path=value.path,line=value.line}
end
local function emit_record(record)
  records[#records+1]=record
  if #records>=64 then M.flush() end
end
local function nominal_channel()
  if not nominals then nominals=N.nominal_references(emit_record) end
  return nominals
end
local function append(record)
  if nominals then nominals.append(record) else emit_record(record) end
end
function M.begin_nominals() return nominal_channel().begin_scope() end
function M.finish_nominals(scope) if nominals then nominals.finish_scope(scope) end end
function M.cancel_nominals(scope) if nominals then nominals.cancel_scope(scope) end end
function M.discard_pending() records=J.array();pending_members={} end
function M.begin_reads()
  local previous=pending_members
  pending_members={}
  return previous
end
function M.finish_reads(previous)
  for _,member in ipairs(pending_members) do
    if not member.called then
      local record=emit_member(member)
      if record then append(record) end
    end
  end
  pending_members=previous or {}
end
function M.cancel_reads(previous) pending_members=previous end
function M.flush()
  if #records==0 then return end
  local batch=records;records=J.array()
  local sdk=seed_builtins and builtins() or nil;seed_builtins=false
  N.emit{operation='module_graph',method='append',records=batch,builtins=sdk}
end
function M.symbol(value) return symbols[value] end
function M.output_reference(value)
  if unbound[value] then unbound[value].referenced=true end
  return M.reference(value)
end
function M.reference(value,slot)
  if value==nil then return nil end
  value=require("typeql.dimensions.core").qualified_receiver(value) or value
  local physical=require('typeql.source').state(value)
  if physical and physical.key then return {['$typeql_binding']=physical.key} end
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
  local symbol=symbols[value]
  if symbol then return symbol..(slot and ':'..slot or '') end
  if S.is(value) then
    local syntax=S.syntax(value)
    if syntax and (slot=='type' or not require('typeql.dimensions.core').stored_owner(value)) then return syntax end
  end
  error('expected a symbolic TypeQL reference',2)
end
function M.returned_dimension(input)
  local D=require('typeql.dimensions.core')
  local key=input.Name
  local name=key and (key.kind=='object' or key.kind=='metric') and key.value.name
  if key and key.kind=='project' and key.value.kind=='module_return' then name=key.value.value end
  local value=D.sets.symbol(name or 'Result')
  local state=D.sets.state(value)
  state.name_reference=input.Name
  state.cell_reference=input.Cell
  D.symbol_dimension(value,{type=value})
  return value
end
function M.returned_object(shape,input,local_fields)
  if shape=='Dimension' then
    local value=M.returned_dimension(input)
    if local_fields then prepared[value]=true end
    return value
  end
  local D=require('typeql.dimensions.core')
  local value=D.symbol_expression()
  local state=D.state(value)
  state.name_reference=input.Name;state.cell_reference=input.Cell
  return value
end
builtins=function()
  local S=require('typeql.dimensions.set')
  local entries,keys={},J.array()
  for name,value in pairs(S) do if S.is(value) then entries[#entries+1]={name=name,value=value} end end
  table.sort(entries,function(a,b) return a.name<b.name end)
  for i,entry in ipairs(entries) do
    local state=S.state(entry.value)
    keys[i]={input=S.syntax(entry.value),name=state.name or entry.name,definition=state.definition and location(state.definition),description=state.description}
  end
  return keys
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
function M.export(namespace,name,value,where,destination)
  local ns=require('typeql.namespaces').state(namespace)
  local valid_name=type(name)=='string' and name:match('^[%a_][%w_]*$')~=nil
  if value==nil then value=M.literal(value) end
  local valid=require('typeql.dimensions.core').sets.is(value) or type(value)=='function'
  -- Unsupported Lua keys are shape facts, never serialized tables/functions.
  -- Rust validates the write and publishes its diagnostic through this ref.
  local base=valid_name and valid and ns and ns.name and M.bind_virtual(value,ns.name,name,where) or nil
  local D=require('typeql.dimensions.core')
  local state=valid_name and valid and (D.stored_owner(value) or D.is_expr(value) and D.state(value))
  local doc=state and rawget(state,'doc') or D.sets.is(value) and rawget(D.sets.state(value),'description') or nil
  local source=state and rawget(state,'name_reference') or D.sets.is(value) and rawget(D.sets.state(value),'name_reference') or nil
  append{kind='export',source=source,doc=doc,ref=token(),namespace=destination or assert(symbols[namespace]),
    name=type(name)=='string' and name or nil,invalid=not valid,
    callable=ns and ns.name and valid_name and type(value)=='function' and require('typeql.runtime.definitions').declare_namespace_function(ns.name,name,value) or nil,
    value=valid_name and valid and type(value)~='function' and M.reference(value) or nil,
    construction=dimension_location(value),location=location(where),
    qualified_local=M.is_prepared(D.qualified_receiver(value)),base_reference=base,
    local_fields=M.is_prepared(D.qualified_receiver(value) or value)}
  if base then prepared[value]=nil;remember(value,base) end
  return valid_name and valid
end

function M.virtual_dimension(...)
  local D=require('typeql.dimensions.core')
  local args=table.pack(...)
  local ref=token();local where=D.scope.location();local value=D.sets.symbol('',where)
  remember(value,ref);D.symbol_dimension(value,{type=value})
  local declaration={ref=ref,location=location(where)}
  declaration.bind=function(namespace,name,export_location)
    D.sets.state(value).name=name
    local parent=args[1]
    append{kind='dimension',ref=ref,namespace=namespace,name=name,arguments=args.n,
      parent=args.n==1 and D.is(parent) and M.reference(parent,'type') or nil,
      parent_location=dimension_location(parent),location=location(export_location)}
  end
  unbound[value]=declaration;prepared[value]=true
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
local function publication_namespace(namespace)
  if not namespace then return nil end
  local state=assert(require('typeql.namespaces').state(namespace),'expected a namespace')
  assert(state.name,'cannot publish through a namespace view')
  return state.name
end
function M.declare(domain,name,returns,options,namespace,site)
  local spec={};for key,value in pairs(options or {}) do spec[key]=value end
  spec.namespace=publication_namespace(namespace);spec.access_path=site.scope.path;spec.definition=site.location
  return M.metric(domain,name,returns,spec)
end
function M.publish_metric(domain,name,value,namespace,path,cube_measure)
  local D=require('typeql.dimensions.core');assert(D.sets.is(domain),'metric receiver must be a dimension')
  local expression=D.expression(value)
  local ref=token()
  if prepared[domain] then
    local input=M.reference(domain)
    append{kind='sdk',name='prepare_field',ref=ref,domain=input,
      value=M.reference(expression),name_field=type(name)=='string' and name or nil,
      qualified=namespace~=nil,location=location(),construction=dimension_location(domain)}
    remember(domain,ref)
    local state=D.sets.state(domain);state.name_reference=nil;state.cell_reference=nil
    return
  end
  append{kind='formula',ref=ref,namespace=publication_namespace(namespace),cube_measure=cube_measure,
    access_path=path,domain=M.reference(domain),name=name,formula={reference=M.reference(expression)},location=location()}
end
function M.metric(domain,name,returns,options,schema_field)
  local D=require('typeql.dimensions.core')
  assert(D.sets.is(domain),'metric domain must be a dimension')
  name=type(name)=='string' and name or ''
  assert(D.sets.is(returns),'source metric requires a declared result dimension')
  options=options or {}
  local value=options.value
  local ref=value and assert(symbols[value]) or token();local loc=options.definition or D.scope.location()
  value=value or D.symbol_declaration{declaration=true,domain=domain,type=not options.nullable and returns or nil,
    declared_type=returns,nullable=options.nullable==true,implementation=options.implementation,
    source=domain,name=name,definition=loc,doc=options.doc,inverse=options.inverse==true}
  local state=D.state(value);state.name=name;state.definition=loc;state.doc=options.doc
  remember(value,ref)
  append{kind='field',ref=ref,namespace=options.namespace,access_path=options.access_path,domain=M.reference(domain),name=name,
    returns=M.reference(returns,'type'),domain_location=dimension_location(domain),
    location=location(loc),doc=options.doc,unique=options.inverse==true or options.unique==true,
    nullable=options.nullable==true,unused=options.unused==true,identity=schema_field and options.identity==true,
    inverse_alias=schema_field and name=='id' and options.inverse==true}
  return value
end
local function file_scope_context()
  -- Caller-supplied display/capture metadata never selects a DSL file scope.
  local actual=require('typeql.dimensions.scope').capture()
  return {path=actual.path}
end
function M.default_namespace(path,namespace)
  append{kind="default_namespace",path=path,namespace=namespace,location=location()}
end
function M.file_scope(path,imports)
  append{kind='file_scope',path=path,scope={imports=imports}}
end
local function node(kind,fields)
  local ref=token()
  fields.kind=kind;fields.ref=ref;fields.location=fields.location or location()
  local value
  if fields.dimension_result then
    local D=require('typeql.dimensions.core')
    value=D.sets.symbol(fields.label or 'Result',fields.location)
    D.symbol_dimension(value,{type=value})
  else value=require('typeql.dimensions.core').symbol_expression() end
  fields.label=nil;fields.dimension_result=nil
  remember(value,ref);append(fields)
  return value
end
local function argument(value)
  local D=require('typeql.dimensions.core')
  value=D.qualified_receiver(value) or value
  if D.sets.is(value) then return {reference=D.stored_owner(value) and M.reference(value),dimension=M.reference(value,'type')} end
  if D.is(value) then
    local state=D.is(value) and D.state(value)
    if state and rawget(state,'literal_syntax') then return state.literal_syntax end
    return {reference=M.reference(value)}
  end
  if D.is_value(value) then
    local state=D.fact_state(value)
    return {value=state.value==nil and J.null or N.scalar(state.value),dtype=M.reference(state.type,'type')}
  end
  if value==nil then return {value=J.null} end
  local kind=type(value)
  if kind=='string' or kind=='number' or kind=='boolean' then
    return {value=N.scalar(value)}
  end
  if require('typeql.util').is_plain(value) then
    local entries=J.object()
    for name,child in pairs(value) do entries[type(name):sub(1,1)..':'..tostring(name)]=argument(child) end
    return {kind='table',entries=entries}
  end
  error('expected scalar expression')
end
function M.build_cube(by,metrics,namespace,path)
  local function named(value,kind)
    assert(require('typeql.util').is_plain(value),'cube '..kind..' require a named table')
    local names={}
    for name in pairs(value) do
      assert(type(name)=='string' and name:match('^[%a_][%w_]*$'),'invalid cube '..kind..' name')
      assert(name~='level','cube reserves the level metric')
      names[#names+1]=name
    end
    table.sort(names)
    return names
  end
  local roles=named(by,'roles')
  local measures=named(metrics,'metrics')
  assert(#roles>0,'cube requires named roles')
  for _,name in ipairs(measures) do
    assert(by[name]==nil,'cube metric conflicts with role '..name)
  end
  local rows=node('sdk',{name='cube_population',by=argument(by),namespace=publication_namespace(namespace),label='CubeRow',dimension_result=true})
  for _,name in ipairs(measures) do
    M.publish_metric(rows,name,metrics[name],namespace,path,true)
  end
  return rows
end
function M.literal(value)
  return node('sdk',{name='literal',value=argument(value)})
end
function M.duration(name,value)
  local syntax={value=N.scalar(value),duration_unit=name}
  local result=node('sdk',{name='duration',value=syntax})
  return result
end
local function qualified_scope(value,path)
  local D=require('typeql.dimensions.core')
  local context=path and {path=path} or file_scope_context()
  local namespace=D.qualified_namespace(value)
  if namespace then
    local state=require('typeql.namespaces').state(namespace)
    context.namespace=state.namespace or state.name;context.views=state.views
    context.source=state.source and M.reference(state.source)
  end
  return context
end
function M.materialized_as(dimension,storage,site)
  local D=require('typeql.dimensions.core')
  assert(D.sets.is(dimension),'materialized_as expects a dimension')
  assert(type(storage)=='table' and type(storage.database)=='string' and storage.database~='' and type(storage.table)=='string' and storage.table~='','materialized_as expects database and table')
  for name in pairs(storage) do assert(name=='database' or name=='table','materialized_as accepts only database and table') end
  local source=require('typeql.source').new()
  local ref=token();remember(source,ref)
  append{kind='sdk',name='binding_source',ref=ref,domain=M.reference(dimension),storage=storage,scope=qualified_scope(dimension,site.scope.path),location=site.location}
  return source
end
function M.catalog(options,path)
  local D=require('typeql.dimensions.core')
  assert(type(options)=='table' and D.sets.is(options.schema),'catalog requires a dimension schema')
  assert(type(options.rows)=='table','catalog requires an explicit rows list')
  assert(options.name==nil or type(options.name)=='string' and options.name~='','catalog name must be a nonempty string')
  for name in pairs(options) do assert(name=='schema' or name=='rows' or name=='name','unknown catalog option '..tostring(name)) end
  local rows=J.array();local count=0
  for index in pairs(options.rows) do assert(type(index)=='number' and index>=1 and index%1==0,'catalog rows must be a dense list');count=count+1 end
  assert(count==#options.rows,'catalog rows must be a dense list')
  for i,row in ipairs(options.rows) do
    assert(require('typeql.util').is_plain(row),'catalog rows must contain column records')
    local copy=J.object()
    for name,value in pairs(row) do
      assert(type(name)=='string' and name~='','catalog columns require nonempty string names')
      local kind=type(value)
      assert(value==J.null or kind=='string' or kind=='boolean' or kind=='number','catalog values must be scalar literals')
      assert(kind~='number' or value==value and value~=math.huge and value~=-math.huge,'catalog literals must be finite')
      copy[name]=value
    end
    rows[i]=copy
  end
  local schema=options.schema
  local source=require('typeql.source').new();local ref=token();remember(source,ref)
  append{kind='sdk',name='binding_catalog',ref=ref,domain=M.reference(schema),rows=rows,label=options.name,scope=qualified_scope(schema,path),location=location()}
  return source
end
function M.reverse(target,physical,builder,options,site)
  local D=require('typeql.dimensions.core');local Source=require('typeql.source')
  assert(D.sets.is(target),'from target must be a dimension')
  assert(type(builder)=='function','from requires an explicit builder function')
  assert(type(options)=='table' and type(options.identity)=='string' and options.identity~='','from requires an explicit inverse identity metric')
  for name in pairs(options) do assert(name=='identity','unknown from option '..tostring(name)) end
  local named=require('typeql.util').is_plain(physical)
  local names,sources,input={},J.array(),{}
  if named then
    for name,source in pairs(physical) do
      assert(type(name)=='string' and name~='','from sources require nonempty string names')
      assert(Source.state(source),'from source '..name..' must be an explicitly selected source handle or finite catalog')
      names[#names+1]=name
    end
    assert(#names>0,'from expects at least one explicitly selected source');table.sort(names)
  else
    assert(Source.state(physical),'from expects an explicitly selected source handle or finite catalog');names[1]=false
  end
  for i,name in ipairs(names) do
    local source=named and physical[name] or physical
    local reference=M.reference(source)
    sources[i]={name=name or 'source',value=reference}
    input[name or 1]=node('sdk',{name='binding_read',source=reference,dimension_result=true,scope=file_scope_context()})
  end
  local decoded=builder(named and input or input[1])
  assert(D.sets.is(decoded) and D.qualified_namespace(decoded),'from builder must return a dimension qualified with its decoded namespace/view')
  append{kind='sdk',name='binding_from',ref=token(),target=M.reference(target),target_scope=qualified_scope(target,site.scope.path),sources=sources,decoded=M.reference(decoded),decoded_scope=qualified_scope(decoded,site.scope.path),identity=options.identity,location=site.location}
  return target
end
function M.product(name,...)
  local D=require('typeql.dimensions.core')
  local args=table.pack(...)
  local named=name=='tuple' and args.n==1 and not D.is(args[1])
  local entries=named and D.sets.product_entries(args[1]) or {}
  if not named then
    assert(args.n>=2,'tq.pair expects at least two dimensions')
    for i=1,args.n do entries[i]={value=args[i]} end
  end
  local values=J.array()
  for i,entry in ipairs(entries) do
    values[i]={name=entry.name,value=argument(entry.value)}
  end
  return node('sdk',{name=name,values=values,named=named,scope=file_scope_context()})
end
function M.named_product(value)
  local product=node("sdk",{name="named_product",value=M.reference(value,"type"),
    dimension_result=true,location=dimension_location(value)})
  prepared[product]=true
  return product
end
function M.image(value,site,...)
  local args=table.pack(...)
  local names
  if args.n>0 then
    if require('typeql.util').is_plain(args[1]) then
      local entries=J.object()
      for index,name in pairs(args[1]) do
        entries[type(index):sub(1,1)..':'..tostring(index)]={value=type(name)=='string' and name or J.null}
      end
      names={kind='table',entries=entries}
    else names={value=J.null} end
  end
  local image=node('sdk',{name='image',value=M.reference(value),
    names=names,argument_count=args.n,
    dimension_result=true,location=site.location})
  prepared[image]=true
  return image
end
function M.support(name,value,site)
  return node('sdk',{name=name,value=M.reference(value),dimension_result=name=='defined',
    scope=site and site.scope or file_scope_context(),location=site and site.location})
end
function M.union(values,options)
  assert(type(values)=='table' and #values>=2,'tq.one_of expects an array of at least two metrics')
  local D=require('typeql.dimensions.core')
  local references=J.array()
  for i,value in ipairs(values) do
    assert(D.is(value),'one_of expects dimensions or metrics as Defined(f)')
    references[i]=M.reference(value)
  end
  options=options or {}
  return node('sdk',{name='one_of',alternatives=references,
    label=options.name or 'Union',dimension_result=true,scope=file_scope_context()})
end
function M.member(receiver,name,namespace)
  assert(type(name)=='string','metric name must be a string')
  local D=require('typeql.dimensions.core')
  local context=file_scope_context()
  if namespace then context.namespace=namespace.namespace or namespace.name;context.views=namespace.views;context.source=namespace.source and M.reference(namespace.source) end
  local value=D.symbol_expression()
  local ref=token()
  local input=D.is_value(receiver) and D.expression(receiver) or receiver
  local member={receiver=receiver,record={
    kind='member',ref=ref,receiver=M.reference(input),name=name,scope=context,location=location()
  }}
  remember(value,ref)
  members[value]=member
  pending_members[#pending_members+1]=member
  return value
end
function M.binary(left,right,operator)
  return node('binary',{left=argument(left),right=argument(right),operator=operator})
end
function M.unary(value,operator)
  return node('unary',{value=M.reference(value),operator=operator})
end
function M.call(value,...)
  local args=table.pack(...)
  local member=members[value]
  if member then
    if rawequal(args[1],member.receiver) then
      member.called=true
      return require('typeql.dimensions.core').invoke_method(member.receiver,member.record,table.pack(table.unpack(args,2,args.n)))
    end
  end
  local arguments=J.array()
  for i=1,args.n do arguments[i]=argument(args[i]) end
  return node('call',{callee=M.reference(value),arguments=arguments})
end
function M.builtin(value,site,values)
  local D=require('typeql.dimensions.core')
  local arguments=J.array()
  for i=1,values.n do arguments[i]=argument(values[i]) end
  local dimension_result=site.name=='filter' and D.sets.is(value)
  return node('call',{callee=M.reference(value),method=site.name,arguments=arguments,
    access_path=site.scope.path,location=site.location,dimension_result=dimension_result})
end
return M
