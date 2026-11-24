-- Symbolic declarations and file-scope facts recorded by Lua.
local N=require('typeql.native')
local J=require('typeql.json')
local M={}
local records=J.array()
local seed_builtins=true
local builtins
local unbound=setmetatable({}, {__mode='k'})
local revisions=setmetatable({}, {__mode='k'})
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
  if current~=generation then
    generation=current;symbols=setmetatable({}, {__mode='k'});revisions=setmetatable({}, {__mode='k'})
  end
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
function M.output_reference(value)
  if unbound[value] then unbound[value].referenced=true end
  return M.reference(value)
end
function M.reference(value,slot)
  if value==nil then return nil end
  value=require("typeql.dimensions.core").qualified_receiver(value) or value
  local revision=revisions[value]
  if revision then return revision..(slot and ':'..slot or '') end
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
builtins=function()
  local S=require('typeql.dimensions.set')
  local entries,keys={},J.array()
  for name,value in pairs(S) do if S.is(value) then entries[#entries+1]={name=name,value=value} end end
  table.sort(entries,function(a,b) return a.name<b.name end)
  for i,entry in ipairs(entries) do
    local state=S.state(entry.value)
    keys[i]={input=S.syntax(entry.value),name=state.name or entry.name,definition=state.definition and location(state.definition)}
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
  name=M.text(name)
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
local function file_scope_context()
  -- Caller-supplied display/capture metadata never selects a DSL file scope.
  local actual=require('typeql.dimensions.scope').location('access')
  return {path=actual.path}
end
function M.default_namespace(path,top_level,namespace)
  append{kind="default_namespace",ref=token(),path=path,top_level=top_level,
    namespace=symbols[namespace],location=location()}
end
function M.file_scope(path,imports)
  append{kind='file_scope',path=path,scope={imports=imports}}
end
local function node(kind,fields,dimension_label,on_call)
  local ref=token()
  fields.kind=kind;fields.ref=ref;fields.location=fields.location or location()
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
local function argument(value,active,depth)
  local D=require('typeql.dimensions.core')
  value=D.qualified_receiver(value) or value
  if D.sets.is(value) then return {reference=D.stored_owner(value) and M.reference(value),dimension=M.reference(value,'type')} end
  if D.is(value) then
    return {reference=M.reference(value)}
  end
  if D.is_value(value) then
    local state=D.fact_state(value)
    local scalar=state.unit and {value=J.null,unit=true} or argument(state.value,active,depth)
    scalar.dtype=not state.unit and M.reference(state.type,'type') or nil
    return scalar
  end
  if value==nil or rawequal(value,J.null) then return {value=J.null} end
  local kind=type(value)
  if M.text(value) or kind=='number' or kind=='boolean' then
    return {value=N.scalar(value)}
  end
  if require('typeql.util').is_plain(value) then
    active=active or {}
    depth=depth or 0
    -- Each nested argument consumes two transport levels. Leave room for the packet.
    if active[value] or depth==60 then return {kind='unsupported'} end
    active[value]=true
    local entries=J.object()
    local other=0
    for name,child in pairs(value) do
      local key
      if M.text(name) then key='s:'..name
      elseif math.type(name)=='integer' and name>0 then key='n:'..name
      else other=other+1;key='x:'..other end
      entries[key]=argument(child,active,depth+1)
    end
    active[value]=nil
    return {kind='table',entries=entries}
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
    context.source=state.source and M.reference(state.source)
  end
  return context
end
function M.materialized_as(dimension,storage,site)
  local source=require('typeql.source').new()
  local ref=token();remember(source,ref)
  append{kind='sdk',name='binding_source',ref=ref,domain=M.reference(dimension),storage=argument(storage),scope=qualified_scope(dimension,site.scope.path),location=site.location}
  return source
end
function M.catalog(options,path)
  local schema=require('typeql.util').is_plain(options) and options.schema
  local source=require('typeql.source').new();local ref=token();remember(source,ref)
  append{kind='sdk',name='binding_catalog',ref=ref,options=argument(options),scope=qualified_scope(schema,path),location=location()}
  return source
end
function M.reverse(target,physical,builder,options,site)
  local D=require('typeql.dimensions.core');local Source=require('typeql.source')
  local named=require('typeql.util').is_plain(physical)
  local sources,input=J.array(),{}
  local ready=true
  local function read(name,source)
    local reference=Source.state(source) and M.reference(source) or nil
    name=M.text(name)
    sources[#sources+1]={name=name,value=reference}
    if reference and name then
      input[name]=node('sdk',{name='binding_read',source=reference,scope=file_scope_context()},'Result')
    else
      ready=false
    end
  end
  if named then
    for name,source in pairs(physical) do read(name,source) end
  else
    read('source',physical)
  end
  local callable=type(builder)=='function'
  local decoded=callable and ready and next(input) and builder(named and input or input.source)
  append{kind='sdk',name='binding_from',ref=token(),target=M.reference(target),
    target_scope=qualified_scope(target,site.scope.path),sources=sources,
    decoded=D.sets.is(decoded) and M.reference(decoded) or nil,
    decoded_scope=qualified_scope(decoded,site.scope.path),callable=callable,
    options=argument(options),location=site.location}
  return target
end
function M.tuple(...)
  local args=table.pack(...)
  local values=J.array()
  for i=1,args.n do values[i]=argument(args[i]) end
  return node('sdk',{name='tuple',values=values,scope=file_scope_context()})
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
  if not M.text(name) then return M.invalid('metric name must be a string') end
  local D=require('typeql.dimensions.core')
  local context=file_scope_context()
  if namespace then context.namespace=namespace.namespace or namespace.name;context.views=namespace.views;context.source=namespace.source and M.reference(namespace.source) end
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
function M.length(kind) return node('sdk',{name='length',symbol_kind=kind}) end
function M.unsupported_operator(operator)
  return node('sdk',{name='unsupported_operator',operator=operator})
end
function M.call(value,...)
  local args=table.pack(...)
  local member=members[value]
  if member then
    if rawequal(args[1],member.receiver) then
      member.called=true
      if member.invoke then return member.invoke(table.unpack(args,1,args.n)) end
      return require('typeql.dimensions.core').invoke_method(member.receiver,member.record,table.pack(table.unpack(args,2,args.n)))
    end
  end
  local arguments=J.array()
  for i=1,args.n do arguments[i]=argument(args[i]) end
  return node('call',{callee=M.reference(value),arguments=arguments})
end
function M.builtin(value,site,values,dimension)
  local arguments=J.array()
  for i=1,values.n do arguments[i]=argument(values[i]) end
  return node('call',{callee=M.reference(value),method=site.name,arguments=arguments,
    location=site.location},dimension and 'Result')
end
return M
