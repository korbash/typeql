local tq=require('typeql')
return function(project,name)
  local Row=project:dimension(name,tq.Number)
  project:metrics(Row,{amount=tq.returns(tq.Number)})
  return Row
end
