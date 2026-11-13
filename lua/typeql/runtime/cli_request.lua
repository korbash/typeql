-- Object handles for one CLI command; framing and process ownership are Rust.
local J=require("typeql.json")
local function new()
require('typeql.runtime.definitions').begin_request()
local objects={}
local handles=setmetatable({}, {__mode="k"})
local function pack(v)
 if v==nil then return J.null end
 if type(v)=='table' or type(v)=='function' or type(v)=='userdata' then local id=handles[v];if not id then objects[#objects+1]=v;id=#objects;handles[v]=id end;return {ref=id} end
 return v
end
local function unpack_value(v)
 if v==J.null then return nil end
 if type(v)=='table' and v.ref then return assert(objects[v.ref],'unknown object') end
 return v
end
local registry
local tests={}
local suite
local session
local function command_session()
 if not session then
  session=require('typeql.lsp.session').new(nil,nil,true)
  local environment=session.environment
  session.environment=function(values)
   values=values or {}
   values.describe=function(name,fn) local old=suite;suite=name;fn();suite=old end
   values.it=function(name,fn) tests[#tests+1]={name=(suite and suite..' / ' or '')..name,fn=fn} end
   return environment(values)
  end
 end
 session.activate()
 return session
end
local function execute(r)
 local active=command_session()
 local v=unpack_value(r.object)
 local args={};for i,a in ipairs(r.args or {}) do args[i]=unpack_value(a) end
 if r.op=='load' then
  registry=active.project()
  require('typeql.native').request{operation='module_graph',method='validate'}
  return pack(registry)
 elseif r.op=='validate' then return require('typeql.native').request{operation='module_graph',method='validate'}
 elseif r.op=='module' then return pack(active.module(r.name))
 elseif r.op=='invoke' then
  local result=require('typeql.runtime.definitions').call(active.module(r.module)[r.name],table.unpack(args,1,#(r.args or {})))
  return r.data and J.decode(J.encode(result)) or pack(result)
 elseif r.op=='file' then return pack(assert(loadfile(r.path,'t',r.data_only and {} or active.environment()))())
 elseif r.op=='get' then return pack(v[r.key])
 elseif r.op=='call' then return pack(require('typeql.runtime.definitions').call(v,table.unpack(args,1,#(r.args or {}))))
 elseif r.op=='method' then return pack(v[r.name](v,table.unpack(args,1,#(r.args or {}))))
 elseif r.op=='keys' then local keys=J.array();for k in pairs(v) do keys[#keys+1]=k end;return keys
 elseif r.op=='json' then return J.decode(J.encode(v))
 elseif r.op=='length' then return #v
 elseif r.op=='type' then return type(v)
 elseif r.op=='interface' then
  local p=require('typeql.presentation');local interface=v:interface();local result={type=p.type_name(v,{values={model=registry}})}
  for _,key in ipairs{'metrics','functions','common_functions'} do
   result[key]=J.array();for _,entry in ipairs(interface[key]) do
    result[key][#result[key]+1]={name=entry.name,kind=entry.kind,description=entry.description,error=entry.error,
      type=entry.metric and not entry.error and p.type_name(entry.metric,{values={model=registry}}),capability=entry.capability and p.capability_name(entry.capability)}
   end
  end
  return result
 elseif r.op=='fields' then
  local metric=require('typeql.metric');local sets=require('typeql.dimensions.set')
  local fields=J.array();for _,entry in ipairs(v:storage_fields():entries()) do
   local s=metric.state(entry.value)
   fields[#fields+1]={name=entry.name,column=entry.name:upper(),type=sets.name(s.type),kind=sets.request('storage',s.type).kind,returns=sets.name(s.returns),nullable=s._engine_nullable==true,unique=s.unique==true,ignored=s.unused==true,doc=entry.description}
  end
  return fields
 elseif r.op=='diagnostics' then
  return {core=require('typeql.native').request{operation='diagnostics',enabled=true},lua_kb=collectgarbage('count'),lua_cpu_seconds=os.clock(),caches=require('typeql.dimensions.set').cache_stats()}
 elseif r.op=='spec_load' then
  active.module(r.module);local names=J.array();for i,t in ipairs(tests) do names[i]=t.name end;return names
 elseif r.op=='spec_run' then
  local ok,err=xpcall(assert(tests[r.index]).fn,debug.traceback);return {ok=ok,error=not ok and tostring(err) or nil}
 end
 error('unknown bridge operation: '..tostring(r.op))
end
return function(request)
 local ok,result=xpcall(function() return require("typeql.native").command(function(r)
   local result=execute(r)
   require('typeql.runtime.definitions').flush()
   if session then require("typeql.lsp.session").flush(session) end
   return result
 end,request) end,debug.traceback)
 return ok and {result=result} or {error=tostring(result),code=require("typeql.native").error_code(result)}
end

end
return {new=new}
