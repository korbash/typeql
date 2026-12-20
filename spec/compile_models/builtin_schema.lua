-- Logical declarations are independent of both table and catalog bindings.

local schema=tq.namespace('builtin_schema')
local objects=tq.namespace('builtin_objects')
for _,name in ipairs{'Europe','Asia','Channels'} do
  local dimension=tq.dimension{key = tq.String};objects[name]=dimension
  dimension:with_namespace(schema).value = dimension.id.key[1]
end
local Event=tq.dimension{key = tq.Integer};objects.Event=Event
local event=Event:with_namespace(schema)
event.identifier = event.id.key[1];event:declare('label',tq.String)
event:declare('amount',tq.Number);event:declare('active',tq.Bool|nil)
event:declare('at',tq.Time);event:declare('work',tq.Hours);event:declare('optional_at',tq.Time|nil)
return objects
