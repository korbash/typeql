local tq=require('typeql')
local core=tq.namespace('core')
core.Row=tq.dimension(tq.Number)
local Row=core.Row
Row.with_namespace(core):declare('visible',tq.Number)
assert(core.visible==nil and core.local_only==nil)
tq.use(core)
local local_only=Row.visible+1
local catalogue=require('typeql.namespaces').catalog()
local exports={}
for _,namespace in ipairs(catalogue) do
 if namespace.name=='core' then
  for _,entry in ipairs(namespace.exports) do exports[entry.name:match('^[^%z]+')]=true end
 end
end
assert(exports.Row and exports.visible,'explicit exports are missing')
assert(not exports.local_only,'an ordinary Lua metric introduced a namespace name')
assert(#require('typeql.namespaces').metadata(nil,local_only)==0,'an ordinary Lua metric acquired export metadata')
assert(tq.is_metric(local_only))
local diagnostics=require('typeql.native').request{operation='module_graph',method='diagnostics'}
assert(#diagnostics==0,'explicit file import lost its metric')
print('ok')
