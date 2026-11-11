local tq=require('typeql')
return function(project,name,representation)
  local Row=project:dimension(name,representation)
  project:metrics(Row,{amount=tq.returns(tq.Number)})
  project:export{memo={[name]=Row}}
  return Row,nil,name
end
