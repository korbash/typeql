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
function M.detached(original)
  return symbol(state(original),debug.getmetatable(original).__call)
end
function M.is(value) return type(value)=='table' and states[value]~=nil end
local function builtin_definition()
  local path,line=file_location(nil,true)
  if path then return {path=path,line=line} end
end
M.empty=symbol{name='Empty',input={['$typeql_bound']='Empty'}}
M.any=symbol{name='Any',input={['$typeql_bound']='Any'}}
function M.builtin(name,_options,on_call)
  return symbol({name=name,definition=builtin_definition(),input={['$typeql_builtin']=name}},on_call)
end
function M.text_parse(_, ...)
  return require('typeql.runtime.declarations').text_parse(...)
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
-- Metamethods report the syntax; Rust checks the operands and forms the result.
local function declarations() return require('typeql.runtime.declarations') end
local comparisons={
  __lt='Lua comparison < or > is not supported for symbolic values; use x:lt(y) or x:gt(y)',
  __le='Lua comparison <= or >= is not supported for symbolic values; use x:lte(y) or x:gte(y)',
  __eq='Lua comparison == or ~= is not supported for symbolic values; use x:eq(y), x:ne(y) or x:is(D)',
}
function M.install_operators(mt,kind)
  for symbol,name in pairs{['+']='__add',['-']='__sub',['/']='__div',['..']='__concat'} do
    mt[name]=function(a,b) return declarations().binary(a,b,symbol) end
  end
  for symbol,name in pairs{['^']='__pow',['%']='__mod',['//']='__idiv',['<<']='__shl',['>>']='__shr',['~']='__bxor'} do
    mt[name]=function() return declarations().unsupported_operator(symbol) end
  end
  -- The complement is internal (semantics §4.2-4.3), so unary ~ is unsupported too.
  mt.__bnot=function() return declarations().unsupported_operator('~') end
  mt.__mul=function(a,b)
    if M.is(a) or M.is(b) then return declarations().positional_product(a,b) end
    return declarations().binary(a,b,'*')
  end
  mt.__len=function() return declarations().length(kind) end
  mt.__unm=function(value) return declarations().unary(value,'-') end
  mt.__bor=function(a,b) return declarations().set_operation('public_union',a,b) end
  mt.__band=function(a,b) return declarations().set_operation('intersection',a,b) end
  if kind=='namespace' then
    mt.__call=function() return declarations().invalid('a namespace is not callable; read its objects as ns.Name') end
  else
    -- Lua converts a comparison result to a boolean: record the diagnostic and
    -- let the module continue with false.
    for name,message in pairs(comparisons) do
      mt[name]=function() declarations().invalid(message);return false end
    end
  end
  return mt
end

function M.syntax(value) return state(value).input end
M.install_operators(mt,'dimension')
mt.__index=function(self,key) return M.lookup(self,key) end
mt.__tostring=M.name
mt.__newindex=function(self,name,value) return require('typeql.dimensions.core').publish(self,name,value) end
require('typeql.dimensions.builtins').define(M)
return M
