-- Native schema construction. Dimensions and declarations exist before SQL
-- lowering; the row engine is used only to build executable query plans.
local M={}
function M.union(values,options)
  return require("typeql.runtime.declarations").union(values,options)
end
return M
