local tq=require('typeql')
tq.use('NamespaceFixtureRaw')
local M={}
function M.declare(base,semantic)
  semantic.Items=base.Items | base.Archive
  --- Twice the amount.
  base.Items:with_namespace(semantic).double=base.Items.amount*2
end
return M
