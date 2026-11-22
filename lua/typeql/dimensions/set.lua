-- Declared set syntax. Rust resolves operands and normalizes types.
local json=require('typeql.json')
local M={}
local states=setmetatable({}, {__mode='k'})
local mt={}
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
function M.invalid(value)
  local adapter={}
  for key,entry in pairs(mt) do adapter[key]=entry end
  adapter.__call=function(self) return self end
  return setmetatable(value,adapter)
end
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
  return symbol{display=display,input={['$typeql_literal']={dtype=state(primitive).input,value=value}}}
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
  return symbol{definition=require('typeql.dimensions.scope').location(),
    formula={operation=method,left=a,right=b,fields=fields}}
end
M.union=function(a,b) return expression('union',a,b) end
M.intersection=function(a,b) return expression('intersection',a,b) end
M.negate=function(a) return expression('negate',a) end
M.product=function(a,b) return expression('product',a,b) end
-- Named products have a canonical field order and a binary SQL representation.
-- Names are part of set identity, not aliases for positional components.
function M.product_entries(fields)
  assert(type(fields)=='table','named product expects a table')
  local entries={}
  local function add(name,value)
    if value~=nil then entries[#entries+1]={name=type(name)=='string' and name or '',value=value} end
  end
  if fields[1]==nil then
    for name,value in pairs(fields) do add(name,value) end
  else
    for _,entry in ipairs(fields) do
      if type(entry)=='table' then add(entry[1],entry[2]) else add('',entry) end
    end
  end
  return entries
end
function M.named_product(entries)
  return expression('named_product',nil,nil,entries)
end
function M.syntax(value)
  local shape=state(value)
  local formula=shape.formula
  if not formula then return shape.input end
  local reference=require('typeql.runtime.declarations').reference
  local fields
  if formula.fields then
    fields=json.array()
    for i,entry in ipairs(formula.fields) do
      fields[i]={name=entry.name,type=M.is(entry.value) and reference(entry.value,'type') or nil}
    end
  end
  return {['$typeql_set']=formula.operation,left=reference(formula.left,'type'),right=reference(formula.right,'type'),fields=fields}
end
function M.public_union(a,b)
  if a==nil then a=M.Null end
  if b==nil then b=M.Null end
  return expression('public_union',a,b)
end
mt.__index=function(self,key) return M.lookup(self,key) end
mt.__bor=M.public_union
mt.__band=M.intersection
mt.__mul=M.product
mt.__bnot=M.negate
mt.__tostring=M.name
mt.__newindex=function(self,name,value) return require('typeql.dimensions.core').publish(self,name,value) end
require('typeql.dimensions.builtins').define(M)
return M
