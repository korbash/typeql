-- Run each model in a fresh process: require caches must not hide construction.
local tq=require('typeql')
tq.set_default_namespace(tq.file_namespace('group_keys'))
local native=require('typeql.native')
local name=assert(arg[1],'expected example module name')
native.construction_scope(function()
  if name=='examples.metrics' then
    -- The public project supplies the declarations that this module imports.
    require('examples.project')
  end
  local value=require(name)
  if name=='spec.cube_support' then
    local rows=value('cube_input')
    local by={day=rows.day:cube(),country=rows.country:cube()}
    local ns=tq.file_namespace('example_cube')
    tq.cube{namespace=ns,by=by,metrics={total=rows.amount:sum{by=by}}}
  end
  require('typeql.runtime.declarations').flush()
end)
