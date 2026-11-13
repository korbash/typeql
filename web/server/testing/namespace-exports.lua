local tq=require('typeql')
local p=tq.project()
local Row=p:dimension('ExportRow',tq.Number)
local local_only=p:metric(Row,'local_only',tq.Number)
local visible=p:metric(Row,'visible',tq.Number)
local core=p:namespace('core')
core.Row=Row
core.visible=visible
assert(core.visible==visible and core.local_only==nil)
assert(tq.type_of(Row.local_only)==tq.Number,'local declaration lost its scope')
local catalogue=require('typeql.namespaces').catalog(p)
local exports={}
for _,namespace in ipairs(catalogue) do
 if namespace.name=='core' then for _,entry in ipairs(namespace.exports) do exports[entry.name]=true end end
end
assert(exports.Row and exports.visible,'explicit exports are missing')
assert(not exports.local_only,'a local metric leaked into the namespace root')
assert(tq.type_of(local_only)==tq.Number)
print('ok')
