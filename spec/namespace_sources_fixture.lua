local tq=require('typeql')
local M={}
function M.declare(project,base)
  base.Items=project:catalog{name='NamespaceItems',
    metrics={id=tq.returns(tq.Number),amount=tq.returns(tq.Number)},
    rows={{id=1,amount=5},{id=2,amount=8}},doc='Synthetic source items.'}
  base.Archive=project:catalog{name='NamespaceArchive',
    metrics={id=tq.returns(tq.Number),amount=tq.returns(tq.Number)},rows={{id=3,amount=2}}}
end
return M
