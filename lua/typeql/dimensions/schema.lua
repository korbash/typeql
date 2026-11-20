-- Native schema construction. Dimensions and declarations exist before SQL
-- lowering; the row engine is used only to build executable query plans.
local M={}
function M.union(values,options)
  return require("typeql.runtime.declarations").union(values,options)
end
--- Create cube rows with named axes, a level metric and named aggregates.
M.cube = require('typeql.native').file_access(function(path, options)
  assert(require('typeql.util').is_plain(options), 'cube expects an options table')
  for name in pairs(options) do
    assert(name=='namespace' or name=='by' or name=='metrics', 'unknown cube option '..tostring(name))
  end
  local ns=require('typeql.namespaces').state(options.namespace)
  assert(ns and ns.name, 'cube requires a publication namespace')
  return require('typeql.runtime.declarations').build_cube(options.by,options.metrics,options.namespace,path)
end)
return M
