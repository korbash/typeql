-- Declared set syntax. Rust resolves operands and normalizes types.
local json=require('typeql.json')
local M={}
local states=setmetatable({}, {__mode='k'})
local methods,mt={},{}
local function state(value)
  return assert(states[value],'expected a dimension')
end
M.state=state
function M.share_reference(value,original) states[value]=state(original) end
local function symbol(shape)
  local value=setmetatable({},mt)
  states[value]=shape
  return value
end
function M.symbol(name,definition) return symbol{name=name,definition=definition} end
function M.is(value) return type(value)=='table' and states[value]~=nil end
local function caller_definition()
  local info=debug.getinfo(3,'Sl')
  return info and {path=info.source:gsub('^@',''),line=info.currentline}
end
M.empty=symbol{name='Empty',input={['$typeql_bound']='Empty'}}
M.any=symbol{name='Any',input={['$typeql_bound']='Any'}}
function M.builtin(name)
  return symbol{name=name,definition=caller_definition(),input={['$typeql_builtin']=name}}
end
function M.refine(name,parent,options)
  local input={['$typeql_refinement']=state(parent).input,predicate=options.predicate,
    temporal=options.temporal,unit=options.unit,step=options.step}
  return symbol{name=name,definition=caller_definition(),input=input}
end
function M.literal(value,primitive)
  local display=type(value)=='string' and string.format('%q',value) or tostring(value)
  return symbol{display=display,input={['$typeql_literal']={dtype=state(primitive).input,kind=type(value),value=value}}}
end
function M.alias(value,name)
  local original=state(value)
  return symbol{name=name,definition=original.definition,input=original.input}
end
function M.name(value)
  local shape=state(value)
  return shape.name or shape.display or '<symbolic dimension>'
end
local function expression(method,a,b,fields)
  return symbol{formula={operation=method,left=a,right=b,fields=fields}}
end
M.union=function(a,b) return expression('union',a,b) end
M.intersection=function(a,b) return expression('intersection',a,b) end
M.negate=function(a) return expression('negate',a) end
M.product=function(a,b) return expression('product',a,b) end
-- Named products have a canonical field order and a binary SQL representation.
-- Names are part of set identity, not aliases for positional components.
function M.product_entries(fields)
  assert(type(fields)=='table','named product expects a table')
  local entries,names={},{}
  local function add(name,value)
    assert(type(name)=='string' and name:match('^[%a_][%w_]*$'),'product field name must be an identifier')
    assert(not names[name],'duplicate field name '..string.format('%q',name))
    names[name]=true
    if value~=nil then entries[#entries+1]={name=name,value=value} end
  end
  if fields[1]==nil then
    for name,value in pairs(fields) do add(name,value) end
  else
    for _,entry in ipairs(fields) do
      assert(type(entry)=='table','product field entry must be a table')
      if entry[2]~=nil then assert(entry[3]==nil or type(entry[3])=='string','product field description must be a string') end
      add(entry[1],entry[2])
    end
  end
  assert(#entries>=2,'named product expects at least two fields')
  table.sort(entries,function(a,b) return a.name<b.name end)
  return entries
end
function M.named_product(entries,binary)
  return expression('named_product',binary,nil,entries)
end
function M.syntax(value)
  local shape=state(value)
  local formula=shape.formula
  if not formula then return shape.input end
  local reference=require('typeql.runtime.declarations').reference
  local fields
  if formula.fields then
    fields=json.array()
    for i,entry in ipairs(formula.fields) do fields[i]={name=entry.name,type=reference(entry.value,'type')} end
  end
  return {['$typeql_set']=formula.operation,left=reference(formula.left,'type'),right=reference(formula.right,'type'),fields=fields}
end
function M.subtract(a,b) return M.intersection(a,M.negate(b)) end
function M.public_union(a,b)
  if a==nil then a=M.Null end
  if b==nil then b=M.Null end
  local result=expression('public_union',a,b)
  return M.on_operation and M.on_operation('union',result,a,b) or result
end
function methods:intersect(other) return M.intersection(self,other) end
function methods:nullable() return M.union(self,M.Null) end
function methods:without_null() return M.subtract(self,M.Null) end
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
mt.__newindex=function(self,name,value) return require('typeql.dimensions.core').publish(self,name,value) end
mt.__call=function(self,...) assert(M.apply,'dimension is not executable'); return M.apply(self,...) end
require('typeql.dimensions.builtins').define(M)
return M
