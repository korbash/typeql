local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.V = G:filter(g.ok:is(true):not_():or_(g.ds:to_date():lt(tq.value(tq.Day, "2026-02-01"))))
local v = s.V:with_namespace(s)
local report = require("cube")
local function roles(input) return {kk = input.ok:choose((input.big * 2), nil)} end
local cube = report(s.V, s, roles, {"kk"}, {{}, {"kk"}}, {cnt = function(input, key) return input:count{by = key} end})
return cube
