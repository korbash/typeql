local tq=require('typeql')
local M={}
function M.declare(base)
  --- Synthetic source items, independent of physical storage.
  base.Items=tq.dimension()
  base.Archive=tq.dimension()
  base.Items.with_namespace(base):declare('amount',tq.Number)
end
return M
