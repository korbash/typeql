local tq=require('typeql')
return function(project,Row)
  project:metrics(Row,{later=tq.returns(tq.Number)})
  return Row
end
