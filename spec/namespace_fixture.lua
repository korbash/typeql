local tq=require('typeql')
tq.use('NamespaceFixtureRaw')
local M={}
function M.declare(base,semantic)
  semantic.Items=base.Items | base.Archive
  semantic.double=tq.metric(base.Items,tq.Number,{
    doc='Twice the amount.',formula=function(row) return row.amount*2 end})
end
return M
