

tq.namespace('fixture_readings').build = function(name)
  local ns=tq.file_namespace(name)
  ns.Reading=tq.dimension()
  local Reading=ns.Reading:with_namespace(ns)
  Reading:declare('id',tq.Number,{inverse=true})
  Reading:declare('day',tq.Day)
  Reading:declare('country',tq.String|nil)
  Reading:declare('sensor',tq.String)
  Reading:declare('amount',tq.Number|nil)
  local source=ns.Reading:materialized_as{database='fixture',table='cube_readings'}
  for _,field in ipairs{'id','day','country','sensor','amount'} do source[field:upper()]=Reading[field] end
  ns.CUBE_READINGS=source
  Reading:require_storage{from = {ns.CUBE_READINGS}}
  return Reading, ns
end
