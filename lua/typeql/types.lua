-- SQL metadata is attached to canonical dimensions. There is no second type model.
local sets=require('typeql.dimensions.set')
local json=require('typeql.json')
local M={}
local metadata=setmetatable({}, {__mode='k'})
local by_key=setmetatable({}, {__mode='v'})
local objects=setmetatable({}, {__mode='v'})
local transmitted=require('typeql.native').transmissions()
local sdk_metadata,sdk_keys,sdk_objects
function M.begin_request()
  sdk_metadata=sdk_metadata or metadata;sdk_keys=sdk_keys or by_key;sdk_objects=sdk_objects or objects
  local function copy(values,mode) local result=setmetatable({}, {__mode=mode});for key,value in pairs(values) do result[key]=value end;return result end
  metadata=copy(sdk_metadata,'k');by_key=copy(sdk_keys,'v');objects=copy(sdk_objects,'v')
  transmitted=require('typeql.native').transmissions()
end
local methods={}
function M.is_type(value) return sets.is(value) end
function M.peek(value) return metadata[value] or by_key[sets.state(value).key] end
function M.state(value)
  assert(sets.is(value),'expected a dimension')
  local key=sets.state(value).key
  local state=metadata[value] or by_key[key]
  if not state then
    local info=sets.request('storage',value)
    state={native_id=require('typeql.native').identity('dimension-metadata',key,false),native_version=1,
      key=key,name=sets.name(value),kind=info.kind,capabilities=info.capabilities,properties={},alternatives={},
      definition=sets.state(value).definition}
    local shape=sets.state(value)
    state.parent=shape.tag=='refinement' and shape.parent or nil
    if shape.tag=='union' then state.alternatives=shape.parts end
    by_key[key]=state
  end
  metadata[value]=state;objects[state.native_id]=value
  return state
end
function M.configure(value,representation,options)
  local state=M.state(value)
  if options and options.project and (objects[state.native_id]~=value or state.project and state.project~=options.project) then
    local copy={};for key,item in pairs(state) do copy[key]=item end
    copy.native_id=require('typeql.native').identity('dimension-view',{key=state.key,
      project=require('typeql.project').state(options.project).native_id})
    copy.native_version=1;copy.properties={};state=copy
    metadata[value]=state;by_key[state.key]=state;objects[state.native_id]=value
  end
  if representation then
    local storage=M.state(representation)
    state.base=representation;state.kind=storage.kind
    state.capabilities=storage.capabilities
    sets.request('configure_storage',value,nil,{kind=storage.kind})
  end
  for key,item in pairs(options or {}) do state[key]=item end
  state.native_version=state.native_version+1
  local ast=package.loaded["typeql.ast"];if ast then ast.update_type(value) end
  return value
end
function M.add_property(value,name,descriptor)
  local state=M.state(value)
  assert(state.properties[name]==nil,'duplicate property '..name..' on dimension '..state.name)
  state.properties[name]=descriptor;state.native_version=state.native_version+1
end
function M.native_id(value) return M.state(value).native_id end
function M.restore_metadata(value,state)
  state.native_version=1
  state.key=sets.state(value).key
  state.capabilities=sets.request('storage',value).capabilities
  state.alternatives=sets.state(value).parts or {}
  metadata[value]=state;by_key[state.key]=state;objects[state.native_id]=value
  transmitted[state.native_id]=state.native_version
end
function M.from_engine(id) return objects[id] end
function M.analyze(method,left,right,options)
  local nodes,seen=json.array(),{}
  local function add(value)
    if not value or seen[value] then return end
    seen[value]=true
    local state=M.state(value)
    add(state.parent)
    if transmitted[state.native_id]==state.native_version then return end
    local node={id=state.native_id,key=state.key,name=state.name,kind=state.kind,
      base=state.parent and M.native_id(state.parent),properties=json.array()}
    for name in pairs(state.properties) do node.properties[#node.properties+1]=name end
    nodes[#nodes+1]=node;transmitted[state.native_id]=state.native_version
  end
  add(left);add(right)
  local request={operation='types',method=method,nodes=nodes,left=left and M.native_id(left),right=right and M.native_id(right)}
  for key,value in pairs(options or {}) do request[key]=value end
  for _,id in ipairs(request.values or {}) do add(objects[id]) end
  if request.null then add(objects[request.null]) end
  local ok,result=pcall(require('typeql.native').request,request)
  if not ok then for _,node in ipairs(nodes) do transmitted[node.id]=nil end;error(result,2) end
  return result
end
function M.intersection(a,b) local t=sets.intersection(a,b);return not sets.is_empty(t) and t or nil end
function methods:is_a(parent) return sets.is(parent) and sets.subtype(self,parent) end
function methods:is_sum() return sets.state(self).tag=='union' end
function methods:alternatives() return M.state(self).alternatives end
function methods:capabilities() return M.state(self).capabilities end
function methods:property(name)
  local owner=M.from_engine(M.analyze('property',self,nil,{name=name}))
  return owner and M.state(owner).properties[name]
end
function methods:property_names() return M.analyze('property_names',self) end
for name,method in pairs(methods) do M[name]=method end
for name,value in pairs{any=sets.any,null=sets.Null,boolean=sets.Bool,number=sets.Number,string=sets.String,
  datetime=sets.Time,date=sets.Date,time=sets.TimeOfDay,month=sets.Month,second=sets.Second,minute=sets.Minute,
  hour=sets.Hour,day=sets.Day,week=sets.Week,quarter=sets.Quarter,year=sets.Year} do M[name]=value end
M.record=sets.base('Record',{primitive='record'})
M.pair=sets.base('Pair',{primitive='pair'})
local literals={['nil']=M.null,boolean=M.boolean,number=M.number,string=M.string}
function M.for_literal(value)
  return assert(literals[type(value)],'unsupported TypeQL literal type '..type(value))
end
function M.end_command() transmitted=require('typeql.native').transmissions() end

return M
