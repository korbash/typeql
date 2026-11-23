-- Declared set syntax. Rust resolves operands and normalizes types.
local file_location=require('typeql.native').file_location
local M={}
local states=setmetatable({}, {__mode='k'})
local mt={__metatable=false}
local function state(value)
  return assert(states[value],'expected a dimension')
end
M.state=state
local function symbol(shape,on_call)
  local metatable=mt
  if on_call then
    metatable={}
    for key,value in pairs(mt) do metatable[key]=value end
    metatable.__call=on_call
  end
  local value=setmetatable({},metatable)
  states[value]=shape
  return value
end
function M.symbol(name,definition,on_call)
  return symbol({name=name,definition=definition},on_call)
end
function M.qualified(original) return symbol(state(original)) end
function M.is(value) return type(value)=='table' and states[value]~=nil end
local function builtin_definition()
  local path,line=file_location(nil,true)
  if path then return {path=path,line=line} end
end
M.empty=symbol{name='Empty',input={['$typeql_bound']='Empty'}}
M.any=symbol{name='Any',input={['$typeql_bound']='Any'}}
function M.builtin(name)
  return symbol{name=name,definition=builtin_definition(),input={['$typeql_builtin']=name}}
end
function M.refine(name,parent,options)
  local input={['$typeql_refinement']=state(parent).input,predicate=options.predicate,
    temporal=options.temporal,unit=options.unit,step=options.step}
  return symbol{name=name,definition=builtin_definition(),input=input}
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
local function expression(method,a,b)
  return symbol{definition=require('typeql.dimensions.scope').location(),
    formula={operation=method,left=a,right=b}}
end
M.intersection=function(a,b) return expression('intersection',a,b) end
M.negate=function(a) return expression('negate',a) end
M.product=function(a,b) return expression('product',a,b) end
function M.syntax(value)
  local shape=state(value)
  local formula=shape.formula
  if not formula then return shape.input end
  local reference=require('typeql.runtime.declarations').reference
  return {['$typeql_set']=formula.operation,left=reference(formula.left,'type'),right=reference(formula.right,'type')}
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
