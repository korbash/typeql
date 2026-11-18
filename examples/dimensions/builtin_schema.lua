-- Logical declarations are independent of both table and catalog bindings.
local tq=require('typeql')
local schema=tq.namespace('builtin_schema')
local objects=tq.namespace('builtin_objects')
for _,name in ipairs{'Europe','Asia','Channels'} do
  local dimension=tq.dimension(tq.String);objects[name]=dimension
  dimension.with_namespace(schema):declare('value',tq.String,{inverse=true})
end
local Event=tq.dimension(tq.Integer);objects.Event=Event
local event=Event.with_namespace(schema)
event:declare('id',tq.Integer,{inverse=true});event:declare('label',tq.String)
event:declare('amount',tq.Number);event:declare('active',tq.Bool|nil)
event:declare('at',tq.Time);event:declare('work',tq.Hours);event:declare('optional_at',tq.Time|nil)
return objects
