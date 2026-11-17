local tq=require('typeql')
local M={}
function M.declare(base)
  --- Synthetic source items, independent of physical storage.
  base.Items=tq.dimension(tq.Number)
  base.Archive=tq.dimension(tq.Number)
  base.Items.with_namespace(base):declare('amount',tq.Number)
end
return M
