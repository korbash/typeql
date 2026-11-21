-- Run each model in a fresh process: require caches must not hide construction.
local tq=require('typeql')
tq.set_default_namespace(tq.file_namespace('group_keys'))
local native=require('typeql.native')
local expect=require('spec.support')
local name=assert(arg[1],'expected example module name')
expect.transport({barriers=0},function()
  native.construction_scope(function()
    local value=require(name)
    if name=='spec.cube_support' then
      local rows=value('barrier_input')
      local by={day=rows.day:cube(),country=rows.country:cube()}
      local ns=tq.file_namespace('barrier_cube')
      tq.cube{namespace=ns,by=by,metrics={total=rows.amount:sum{by=by}}}
    end
    require('typeql.runtime.declarations').flush()
  end)
end)
