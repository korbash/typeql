local tq=require('typeql')
local M={}
function M.declare(base)
  --- Synthetic source items, independent of physical storage.
  base.Items=tq.dimension(tq.Number)
  base.Archive=tq.dimension(tq.Number)
  base.amount=tq.metric(base.Items,tq.Number)
end
return M
