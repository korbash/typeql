local tq=require('typeql')
return {
  declare=function(project,name,callback)
    local Row=project:dimension(name,tq.Number)
    project:metrics(Row,{amount=tq.returns(tq.Number)})
    if callback then callback(Row) end
    return Row
  end,
  query=function(project,name)
    local Row=project:dimension(name,tq.Number)
    project:metrics(Row,{amount=tq.returns(tq.Number)})
    assert(tq.type_of(Row.amount)==tq.Number)
    return Row
  end,
}
