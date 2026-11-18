local tq=require('typeql')

return function(name)
  local ns=tq.file_namespace(name)
  ns.Reading=tq.dimension(tq.Number)
  local Reading=ns.Reading.with_namespace(ns)
  Reading:declare('id',tq.Number,{inverse=true})
  Reading:declare('day',tq.Day)
  Reading:declare('country',tq.String|nil)
  Reading:declare('sensor',tq.String)
  Reading:declare('amount',tq.Number|nil)
  local source=Reading:materialized_as{database='fixture',table='cube_readings'}
  local decoder=tq.file_namespace(name..'_decoder')
  Reading:from(source,function(read)
    local raw=read.with_namespace(source.columns)
    local out=read.with_namespace(decoder)
    for _,field in ipairs{'id','day','country','sensor','amount'} do out[field]=raw[field] end
    return out
  end,{identity='id'})
  return Reading
end
