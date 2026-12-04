tq.namespace("local_ph14").third = function()
local s = tq.namespace("s")
local v = s.Deal:with_namespace(tq.file_namespace("o3"))
v.x = s.Deal:with_namespace(s).amt:nope()
return v
end
