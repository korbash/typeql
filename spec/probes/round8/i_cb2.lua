local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local report = require("cube")
local function roles(input) return {d = input.ok:choose(input.ds:to_date(), nil), k = input.k} end
local cube = report(G, s, roles, {"d", "k"}, {{}, {"d"}, {"d", "k"}}, {cnt = function(input, key) return input:count{by = key} end})
return cube
