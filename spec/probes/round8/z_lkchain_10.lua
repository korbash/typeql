local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local Cal, cal = W.Cal, W.cal
s.V = G:filter(g.ok)
local v = s.V:with_namespace(s)
local out = s.V:with_namespace(O)
out.id = v.id
local x = cal.id:inverse(v.ds:to_date())
x = cal.id:inverse(s.V:case{{x:is_not(), x:with_namespace(s).id}, default = v.at:to_timezone(v.zone):to_day()})
x = cal.id:inverse(s.V:case{{x:is_not(), x:with_namespace(s).id}, default = v.at:to_timezone(v.zone):to_day()})
x = cal.id:inverse(s.V:case{{x:is_not(), x:with_namespace(s).id}, default = v.at:to_timezone(v.zone):to_day()})
x = cal.id:inverse(s.V:case{{x:is_not(), x:with_namespace(s).id}, default = v.at:to_timezone(v.zone):to_day()})
x = cal.id:inverse(s.V:case{{x:is_not(), x:with_namespace(s).id}, default = v.at:to_timezone(v.zone):to_day()})
x = cal.id:inverse(s.V:case{{x:is_not(), x:with_namespace(s).id}, default = v.at:to_timezone(v.zone):to_day()})
x = cal.id:inverse(s.V:case{{x:is_not(), x:with_namespace(s).id}, default = v.at:to_timezone(v.zone):to_day()})
x = cal.id:inverse(s.V:case{{x:is_not(), x:with_namespace(s).id}, default = v.at:to_timezone(v.zone):to_day()})
x = cal.id:inverse(s.V:case{{x:is_not(), x:with_namespace(s).id}, default = v.at:to_timezone(v.zone):to_day()})
x = cal.id:inverse(s.V:case{{x:is_not(), x:with_namespace(s).id}, default = v.at:to_timezone(v.zone):to_day()})
out.n = x:with_namespace(s).name
return out
