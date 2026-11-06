-- Declared shape metadata only. Type inference and operation selection live in Rust.
local sets=require('typeql.dimensions.set')
local M={}
local metadata=setmetatable({}, {__mode='k'})
local by_key=setmetatable({}, {__mode='v'})
local sdk_metadata,sdk_keys
function M.begin_request()
  sdk_metadata=sdk_metadata or metadata;sdk_keys=sdk_keys or by_key
  local function copy(values,mode) local result=setmetatable({}, {__mode=mode});for key,value in pairs(values) do result[key]=value end;return result end
  metadata=copy(sdk_metadata,'k');by_key=copy(sdk_keys,'v')
end
function M.is_type(value) return sets.is(value) end
function M.peek(value) return metadata[value] or by_key[sets.state(value).key] end
function M.state(value)
  assert(sets.is(value),'expected a dimension')
  local shape=sets.state(value)
  local state=metadata[value] or by_key[shape.key]
  if not state then
    state={key=shape.key,name=sets.name(value),properties={},alternatives=shape.parts or {},
      definition=shape.definition,parent=shape.tag=='refinement' and shape.parent or nil}
    by_key[shape.key]=state
  end
  metadata[value]=state
  return state
end
function M.configure(value,representation,options)
  local state=M.state(value)
  if options and options.project and state.project and state.project~=options.project then
    local copy={};for key,item in pairs(state) do copy[key]=item end
    copy.properties={};state=copy;metadata[value]=state;by_key[state.key]=state
  end
  if representation then state.base=representation;sets.request('configure_storage',value,representation) end
  for key,item in pairs(options or {}) do state[key]=item end
  local ast=package.loaded['typeql.ast'];if ast then ast.update_type(value) end
  return value
end
function M.add_property(value,name,descriptor)
  local state=M.state(value)
  assert(state.properties[name]==nil,'duplicate property '..name..' on dimension '..state.name)
  state.properties[name]=descriptor
end
function M.restore_metadata(value,state)
  local shape=sets.state(value)
  state.key=shape.key;state.alternatives=shape.parts or {}
  metadata[value]=state;by_key[state.key]=state
end
-- These accessors enumerate the declared shape for SDK code. They do not choose
-- a member or an overload on an expression; the record executor owns that lookup.
function M.property(value,name)
  local seen={}
  while value do
    assert(not seen[value],'cyclic dimension metadata');seen[value]=true
    local state=M.state(value)
    if state.properties[name] then return state.properties[name] end
    value=state.parent
  end
end
function M.property_names(value)
  local names,seen={},{}
  while value do
    assert(not seen[value],'cyclic dimension metadata');seen[value]=true
    local state=M.state(value)
    for name in pairs(state.properties) do names[name]=true end
    value=state.parent
  end
  return require('typeql.util').sorted_keys(names)
end
for name,value in pairs{any=sets.any,null=sets.Null,boolean=sets.Bool,number=sets.Number,string=sets.String,
  datetime=sets.Time,date=sets.Date,time=sets.TimeOfDay,month=sets.Month,second=sets.Second,minute=sets.Minute,
  hour=sets.Hour,day=sets.Day,week=sets.Week,quarter=sets.Quarter,year=sets.Year} do M[name]=value end
M.record=sets.base('Record',{primitive='record'})
M.pair=sets.base('Pair',{primitive='pair'})
local literals={['nil']=M.null,boolean=M.boolean,number=M.number,string=M.string}
function M.for_literal(value)
  return assert(literals[type(value)],'unsupported TypeQL literal type '..type(value))
end
return M
