local tq = require("typeql")
local s = tq.namespace("s")
local x = s.Deal:with_namespace(s).amt:no_such_method()
return s.Deal
