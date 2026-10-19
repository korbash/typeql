-- Code is cached by require; declarations are created for each project call.
local tq=require('typeql')
local M={}
function M.declare(project,base,semantic,sources)
  semantic.Items=tq.one_of(sources,{name='NamespaceUnion',doc='Combined items.'})
  semantic.double=project:metric(base.Items,'double',tq.Number,{
    doc='Twice the amount.',formula=function(row) return row.amount*2 end})
  semantic.query=function() return semantic.Items.amount end
end
function M.model()
  local project=tq.project()
  local raw,core=project:namespace('raw'),project:namespace('core')
  require('spec.namespace_sources_fixture').declare(project,raw)
  M.declare(project,raw,core,{raw.Items,raw.Archive})
  return {project=project}
end
return M
