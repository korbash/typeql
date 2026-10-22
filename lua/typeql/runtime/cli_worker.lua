-- Object transport for the Rust CLI. Command policy, traversal and output live in Rust.
local sdk=assert(os.getenv('TYPEQL_LIBRARY_ROOT'))
local root=assert(os.getenv('TYPEQL_ROOT'))
package.path=table.concat({sdk..'/lua/?.lua',sdk..'/lua/?/init.lua',root..'/lua/?.lua',root..'/lua/?/init.lua',root..'/?.lua',root..'/?/init.lua',sdk..'/?.lua',package.path},';')
local J=require('typeql.json')
require('typeql.native').binary_stdio()
local output=io.stdout
_G.print=function(...) local a={...};for i,v in ipairs(a) do a[i]=tostring(v) end;io.stderr:write(table.concat(a,'\t'),'\n') end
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
local function execute(r)
 local v=unpack_value(r.object)
 local args={};for i,a in ipairs(r.args or {}) do args[i]=unpack_value(a) end
 if r.op=='load' then session=session or require('typeql.lsp.session').new();registry=session.project();return pack(registry)
 elseif r.op=='module' then return pack(require(r.name))
 elseif r.op=='invoke' then
  local result=require('typeql.runtime.definitions').call(require(r.module)[r.name],table.unpack(args,1,#(r.args or {})))
  return r.data and J.decode(J.encode(result)) or pack(result)
 elseif r.op=='file' then return pack(assert(loadfile(r.path,'t',r.data_only and {} or _G))())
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
  local metric=require('typeql.metric');local sets=require('typeql.dimensions.set');local types=require('typeql.types');local rt=require('typeql.result_type')
  local fields=J.array();for _,entry in ipairs(v:storage_fields():entries()) do
   local s=metric.state(entry.value)
   fields[#fields+1]={name=entry.name,column=entry.name:upper(),type=sets.name(s.type),kind=types.state(s.type).kind,returns=sets.name(s.returns),nullable=rt.is_nullable(s.returns),unique=s.unique==true,ignored=s.unused==true,doc=entry.description}
  end
  return fields
 elseif r.op=='diagnostics' then
  return {core=require('typeql.native').request{operation='diagnostics',enabled=true},lua_kb=collectgarbage('count'),lua_cpu_seconds=os.clock(),caches=require('typeql.dimensions.set').cache_stats()}
 elseif r.op=='spec_load' then
  _G.describe=function(name,fn) local old=suite;suite=name;fn();suite=old end
  _G.it=function(name,fn) tests[#tests+1]={name=(suite and suite..' / ' or '')..name,fn=fn} end
  require(r.module);local names=J.array();for i,t in ipairs(tests) do names[i]=t.name end;return names
 elseif r.op=='spec_run' then
  local ok,err=xpcall(assert(tests[r.index]).fn,debug.traceback);return {ok=ok,error=not ok and tostring(err) or nil}
 end
 error('unknown bridge operation: '..tostring(r.op))
end
for line in io.lines() do
 local request=J.decode(line)
 local ok,result=xpcall(function() return require('typeql.native').command(function(r)
   local result=execute(r)
   if session then require('typeql.lsp.session').flush(session) end
   return result
 end,request) end,debug.traceback)
 if os.getenv('TYPEQL_STORAGE_TRACE') then io.stderr:write('typeql-storage: op='..request.op..' model_built='..tostring(require('typeql.runtime.definitions').built==true)..'\n') end
 local rebind=not ok and require('typeql.native').error_code(result)=='rebind'
 output:write(J.encode(ok and {result=result} or {error=rebind and 'model binding required' or tostring(result),code=not ok and require('typeql.native').error_code(result) or nil}),'\n');output:flush()
end
