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
  if name=='spec.readings_fixture' then
    local rows, columns = value('report_input')
    local report = require('spec.grouped_report')
    local totals = report(rows, columns,
      function(input) return {day=input.day,country=input.country} end,
      {'country','day'}, {{},{'country'},{'day'},{'country','day'}},
      {total=function(input,key) return input.amount:sum{by=key} end})
    local ns=tq.file_namespace('example_cube')
    ns:with_fields_in(ns).Totals=totals
  end
  require('typeql.runtime.declarations').flush()
end)
