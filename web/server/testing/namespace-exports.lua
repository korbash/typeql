local tq=require('typeql')
local core=tq.namespace('core')
core.Row=tq.dimension(tq.Number)
local Row=core.Row
local visible=tq.metric(Row,tq.Number)
core.visible=visible
assert(require('typeql.namespaces').semantic_id(core.visible)==require('typeql.namespaces').semantic_id(visible) and core.local_only==nil)
tq.use(core)
local local_only=Row.visible+1
assert(tq.type_of(Row.visible)==tq.Number,'explicit file import lost its metric')
local catalogue=require('typeql.namespaces').catalog()
local exports={}
for _,namespace in ipairs(catalogue) do
 if namespace.name=='core' then for _,entry in ipairs(namespace.exports) do exports[entry.name]=true end end
end
assert(exports.Row and exports.visible,'explicit exports are missing')
assert(not exports.local_only,'an ordinary Lua metric introduced a namespace name')
assert(#require('typeql.namespaces').metadata(nil,local_only)==0,'an ordinary Lua metric acquired export metadata')
assert(tq.type_of(local_only)==tq.Number)
print('ok')
