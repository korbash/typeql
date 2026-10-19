-- Set-theoretic types. Named bases are disjoint; aliases retain identity.
-- Negation is internal to inclusion/emptiness and does not widen the public |.
local M = {}
local states = setmetatable({}, { __mode = 'k' })
local cache, serial = setmetatable({}, {__mode="v"}), 0
-- Native responses contain type keys. Keep their decoded nodes alive until
-- the caller has converted those keys to dimensions, without retaining graphs.
local response_types = setmetatable({}, {__mode='k'})
local methods, mt = {}, {}
local function state(x) return assert(states[x], 'expected a dimension') end
M.state = state
function M.canonical(value) return cache[state(value).key] end
function M.canonical_snapshot()
  local values={};for key,value in pairs(cache) do values[key]=value end;return values
end
function M.restore_canonical_snapshot(values) cache=setmetatable(values,{__mode='v'}) end
function M.restore_canonical(value,canonical)
  local s=state(value)
  if canonical and canonical~=value then s.canonical_of=canonical
  else s.canonical_of=nil;cache[s.key]=value end
end
function M.is(x) return type(x) == 'table' and states[x] ~= nil end
local function caller_definition()
  local info=debug.getinfo(3,"Sl");return info and {path=info.source:gsub("^@",""),line=info.currentline} or nil
end
local function node(s)
  if s.key and cache[s.key] then return cache[s.key] end
  local x = setmetatable({}, mt); states[x] = s
  if s.key then cache[s.key] = x end
  return x
end
M.empty = node { tag='empty', key='0', name='Empty', base_union=true }
M.any = node { tag='any', key='1', name='Any' }
function M.base(name, options)
  assert(type(name)=='string' and name:match('^[%a_][%w_]*$'), 'invalid dimension name')
  options = options or {}
  local definition=options.definition or caller_definition() or {}
  serial=require('typeql.native').identity('nominal-dimension',{name=name,project=options.project_id,
    primitive=options.primitive,path=definition.path,line=definition.line})
  return node { tag='atom', key='a'..serial, name=name, primitive=options.primitive,
    base_union=true, definition=definition, description=options.description }
end
-- Refinements share a carrier with their parent. Siblings may overlap: a
-- Monday can also be the first day of a month. They are not nominal bases.
function M.refine(name, parent, options)
  options=options or {}
  assert(options.accepts==nil,'Lua membership callbacks are unsupported; declare a Rust predicate')
  local definition=options.definition or caller_definition() or {}
  serial=require('typeql.native').identity('refinement',{name=name,parent=state(parent).key,
    path=definition.path,line=definition.line,predicate=options.predicate,temporal=options.temporal,
    unit=options.unit,step=options.step,identity_key=options.identity_key})
  return node { tag='refinement', key='r'..serial, name=name, parent=parent,
    base_union=true, definition=definition, predicate=options.predicate, temporal=options.temporal,
    unit=options.unit, step=options.step, description=options.description }
end
local function construction(method,a,b)
  local result=M.request(method,a,b)
  if result.reference=='left' then return a end
  if result.reference=='right' then return b end
  return assert(M.from_key(result.type),'Rust constructor returned an unknown dimension')
end
M.carrier=function(x) return construction('carrier',x) end
M.nonnull=function(x) return construction('nonnull',x) end
M.union=function(a,b) return construction('union',a,b) end
M.intersection=function(a,b) return construction('intersection',a,b) end
M.negate=function(a) return construction('negate',a) end
M.product=function(a,b) return construction('product',a,b) end
-- Named products have a canonical field order and a binary SQL representation.
-- Names are part of set identity, not aliases for positional components.
function M.product_entries(fields)
  local entries=require('typeql.fields').new(fields):entries()
  assert(#entries>=2,'named product expects at least two fields')
  for _,entry in ipairs(entries) do
    assert(entry.name:match('^[%a_][%w_]*$'),'product field name must be an identifier')
  end
  table.sort(entries,function(a,b) return a.name<b.name end)
  return entries
end
function M.named_product(entries,binary)
  local fields,values=require('typeql.json').array(),{}
  for i,entry in ipairs(entries) do values[i]=entry.value;fields[i]={name=entry.name,type=state(entry.value).key} end
  local result=M.request('named_product',binary,nil,{types=values,fields=fields})
  if result.reference=='left' then return binary end
  return assert(M.from_key(result.type))
end
local named_paths=setmetatable({}, {__mode='k'})
local named_path_stats={hits=0,misses=0}
local packet_count,packet_nodes,packet_roots=0,0,0
local named_path_size={}
function M.named_path(dtype,name)
  local entries=named_paths[dtype]
  if not entries then entries={[named_path_size]=0};named_paths[dtype]=entries end
  if entries[name]~=nil then named_path_stats.hits=named_path_stats.hits+1;return entries[name] end
  named_path_stats.misses=named_path_stats.misses+1
  local result=M.request('named_path',dtype,nil,{name=name})
  if entries[named_path_size]>=512 then entries={[named_path_size]=0};named_paths[dtype]=entries end
  entries[name]=result;entries[named_path_size]=entries[named_path_size]+1;return result
end
function M.cache_stats() return {named_path_hits=named_path_stats.hits,named_path_misses=named_path_stats.misses,packet_count=packet_count,packet_nodes=packet_nodes,packet_roots=packet_roots} end
function M.components(x)
  local s=state(x)
  if s.tag~='product' then return {} end
  return s.fields or {{name='left',type=s.left,path={'left'}},{name='right',type=s.right,path={'right'}}}
end
function M.literal(value,primitive)
  local result=M.request('literal',primitive,nil,{value=require('typeql.native').scalar(value)})
  return assert(M.from_key(result.type,result))
end
-- The adapter retains syntax nodes; Rust owns all set decisions.
local transmitted={}
local responses={}
function M.from_key(key,response)
  local value=response and response_types[response] and response_types[response][key] or cache[key]
  if value or key==nil or key=='' then return value end
  local result=require('typeql.native').request{operation='sets',method='restore',left=key}
  M.decode(result,{})
  return assert(M.from_key(key,result),'missing saved dimension '..key)
end
local function import(nodes,preferred,root)
  -- Reuse immutable Lua types supplied by the caller. Only new nodes need
  -- decoding; retaining this map also pins their shared dependencies.
  local incoming, resolved={},setmetatable({}, {__index=preferred})
  for _,n in ipairs(nodes or {}) do incoming[n.key]=n end
  local function get(key)
    if key==nil or key=='' then return nil end
    if preferred[key] then
      local canonical=preferred[key]
      while state(canonical).canonical_of or state(canonical).alias_of do canonical=state(canonical).canonical_of or state(canonical).alias_of end
      cache[key]=canonical;resolved[key]=preferred[key]
      return preferred[key]
    end
    local existing=resolved[key] or cache[key]
    if existing then resolved[key]=existing;return existing end
    local n=assert(incoming[key],'missing Rust set node '..key)
    local s={tag=n.tag,key=n.key,base_union=n.base_union}
    local value
    if key==root then s.key=nil;value=node(s);s.key=key;cache[key]=value else value=node(s) end
    resolved[key]=value;transmitted[key]=true
    if n.name~='' then s.name=n.name end
    if n.schema~='' then s.schema=n.schema end
    for _,name in ipairs{'parent','left','right'} do s[name]=get(n[name]) end
    if n.primitive~='' then s.primitive=(incoming[n.primitive] or cache[n.primitive]) and get(n.primitive) or n.primitive end
    if n.tag=='not' then s.value=s.parent;s.parent=nil
    elseif n.tag=='literal' then
      if n.value==require('typeql.json').null then s.value=nil else s.value=n.value end
    end
    if #n.parts>0 then s.parts={};for i,key in ipairs(n.parts) do s.parts[i]=get(key) end end
    if #n.fields>0 then s.fields={};for i,field in ipairs(n.fields) do s.fields[i]={name=field.name,type=get(field.type),path=field.path} end end
    return value
  end
  for _,n in ipairs(nodes or {}) do get(n.key) end
  return resolved
end
local input_packets=setmetatable({}, {__mode='k'})
function M.end_command()
  responses={};named_paths=setmetatable({}, {__mode='k'})
  input_packets=setmetatable({}, {__mode='k'})
  packet_count,packet_nodes,packet_roots=0,0,0
end
local packet_slot={}
function M.prepare(method,a,b,options)
  local json=require('typeql.json')
  local roots={a or M.empty,b or M.empty,M.Null}
  for _,t in ipairs(options and options.types or {}) do roots[#roots+1]=t end
  -- Bound retained combinations, including long catalogue root lists. Weak
  -- type keys alone cannot bound packets whose roots belong to the live model.
  if packet_count>=128 or packet_nodes>=8192 or packet_roots>=8192 then
    input_packets=setmetatable({}, {__mode='k'})
    packet_count,packet_nodes,packet_roots=0,0,0
  end
  local branch=input_packets
  for _,root in ipairs(roots) do
    local child=branch[root]
    if not child then child=setmetatable({}, {__mode='k'});branch[root]=child end
    branch=child
  end
  local packet=branch[packet_slot]
  if not packet then
    local preferred,descriptions,seen={},json.array(),{}
    local function remember(x)
      if not x then return end
      local s=state(x)
      if seen[s.key] then return end
      seen[s.key]=true;preferred[s.key]=x
      -- Known nodes need their Lua owner map, but no new syntax descriptor.
      local n
      if not transmitted[s.key] then
        n={key=s.key,tag=s.tag,name=s.name,schema=s.schema,singleton=s.singleton,
          temporal=s.temporal,unit=s.unit,step=s.step,predicate=s.predicate,base_union=s.base_union}
        descriptions[#descriptions+1]=n
      end
      for _,name in ipairs{'parent','left','right','primitive'} do
        if type(s[name])=='table' then remember(s[name]);if n then n[name]=state(s[name]).key end
        elseif s[name] and n then n[name]=s[name] end
      end
      if s.tag=='not' then remember(s.value);if n then n.parent=state(s.value).key end
      elseif s.tag=='literal' and n then n.value=s.value end
      if s.parts then
        if n then n.parts=json.array() end
        for i,p in ipairs(s.parts) do remember(p);if n then n.parts[i]=state(p).key end end
      end
      if s.fields then
        if n then n.fields=json.array() end
        for i,f in ipairs(s.fields) do remember(f.type);if n then n.fields[i]={name=f.name,type=state(f.type).key,path=json.array(f.path)} end end
      end
    end
    remember(M.empty);remember(M.any);remember(M.Null)
    remember(a);remember(b)
    for _,t in ipairs(options and options.types or {}) do remember(t) end
    local known=json.array();for key in pairs(preferred) do known[#known+1]=key end
    packet_count=packet_count+1;packet_nodes=packet_nodes+#known;packet_roots=packet_roots+#roots
    packet={preferred=preferred,known=known,descriptions=descriptions}
    branch[packet_slot]=packet
  end
  local nodes=json.array()
  for _,n in ipairs(packet.descriptions) do if not transmitted[n.key] then nodes[#nodes+1]=n end end
  local request={known=packet.known,operation='sets',method=method,nodes=nodes,
    left=a and state(a).key,right=b and state(b).key,null=state(M.Null).key}
  for name,value in pairs(options or {}) do if name~='types' then request[name]=value end end
  return request,packet.preferred
end
function M.decode(result,preferred)
  if type(result)=='table' and result.nodes then
    local root=type(result.value)=='table' and result.value.reference=='new' and result.value.type or nil
    local decoded=#result.nodes==0 and (preferred or {}) or import(result.nodes,preferred or {},root)
    if type(result.value)=='table' then response_types[result.value]=decoded end
    return result.value
  end
  return result
end
function M.transport_result(request,success)
  local function packet(value)
    if type(value)~='table' then return end
    for _,node in ipairs(value.nodes or {}) do if node.key then transmitted[node.key]=success or nil end end
  end
  packet(request);packet(request.scalar);packet(request.semantics)
  if request.builder then packet(request.builder.semantics) end
end
function M.request(method,a,b,options)
  local request,preferred=M.prepare(method,a,b,options)
  local ok,result=pcall(require('typeql.native').request,request)
  if not ok then for _,n in ipairs(request.nodes) do transmitted[n.key]=nil end;error(result,2) end
  return M.decode(result,preferred)
end

local function analyze(method,a,b,value)
  local key=method..':'..state(a).key..':'..(b and state(b).key or '')
  if value==nil and responses[key]~=nil then return responses[key] end
  local result=M.request(method,a,b,{value=value})
  if value==nil then responses[key]=result end
  return result
end
function M.is_empty(x) return analyze('empty',x) end
function M.subtype(a,b) return analyze('subtype',a,b) end
function M.equal(a,b) return analyze('equal',a,b) end
function M.disjoint(a,b) return analyze('disjoint',a,b) end
function M.accepts(x,value) return analyze('accepts',x,nil,value) end
function M.subtract(a,b) return M.intersection(a,M.negate(b)) end
function M.name(x)
  local s=state(x)
  if s.name then return s.name end
  if s.tag=='literal' then return type(s.value)=='string' and string.format('%q',s.value) or tostring(s.value) end
  if s.tag=='product' then
    if s.fields then
      local names={}
      for i,field in ipairs(s.fields) do names[i]=field.name..': '..M.name(field.type) end
      return '{ '..table.concat(names,', ')..' }'
    end
    local function component(t)
      local n=state(t);local name=M.name(t)
      return not n.name and (n.tag=='union' or n.tag=='intersection') and ('('..name..')') or name
    end
    return '('..component(s.left)..' × '..component(s.right)..')'
  end
  if s.tag=='not' then return '~('..M.name(s.value)..')' end
  local names={}; for i,p in ipairs(s.parts) do names[i]=M.name(p) end
  table.sort(names)
  return table.concat(names,s.tag=='union' and ' | ' or ' & ')
end
function M.alias(x,name,definition)
  local s={}; for k,v in pairs(state(x)) do s[k]=v end
  s.alias_of=s.alias_of or x
  s.name=name; s.definition=definition or s.definition; s.key=nil
  local y=node(s); state(y).key=state(x).key
  return y
end
function M.restore(key,spec)
  local base=M.from_key(key)
  if not spec.alias then
    while state(base).alias_of do base=state(base).alias_of end
    local s=state(base)
    local composite=s.tag=='union' or s.tag=='intersection' or s.tag=='product' or s.tag=='not'
    if s.name==spec.name and not (spec.isolate and composite) then
      s.definition=spec.definition;s.description=spec.description
      cache[key]=base;return base
    end
  end
  local s={};for k,v in pairs(state(base)) do s[k]=v end
  s.key=nil;s.alias_of=spec.alias and (s.alias_of or base) or nil
  s.name=spec.name;s.definition=spec.definition;s.description=spec.description
  local value=node(s);s.key=key
  return value
end
function M.public_union(a,b)
  local result=construction('public_union',a,b)
  return M.on_operation and M.on_operation('union',result,a,b) or result
end
function methods:is_subset(other) return M.subtype(self,other) end
function methods:intersect(other) return M.intersection(self,other) end
function methods:nullable() return M.union(self,M.Null) end
function methods:without_null() return M.subtract(self,M.Null) end
function methods:named(name,doc)
  if M.rename then return M.rename(self,name,doc) end
  return M.alias(self,name)
end
mt.__index=function(self,key)
  if methods[key] then return methods[key] end
  if M.lookup then local v=M.lookup(self,key); if v~=nil then return v end end
  return methods[key]
end
mt.__bor=M.public_union
mt.__band=function(a,b) local t=M.intersection(a,b);return M.on_operation and M.on_operation('intersection',t,a,b) or t end
mt.__mul=function(a,b) local t=M.product(a,b);return M.on_operation and M.on_operation('product',t,a,b) or t end
mt.__bnot=M.negate
mt.__tostring=M.name
mt.__newindex=function() error('dimensions are immutable',2) end
mt.__call=function(self,...) assert(M.apply,'dimension is not executable'); return M.apply(self,...) end
require('typeql.dimensions.builtins').define(M)
return M
