local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w9")(s, dwh)
local P, p, Cal, cal, Num, num = W.P, W.p, W.Cal, W.cal, W.Num, W.num
local O = tq.file_namespace("output")
local function cn(k) return cal.id:inverse(k):with_namespace(s) end
local function nn(k) return num.id:inverse(k):with_namespace(s) end
local N1, N2, N3 = nn(p.d), nn(p.c), nn(p.v)
local report = require("cube")
local M = {cnt = function(input, key) return input:count{by = key} end, sm = function(input, key) return input.v:sum{by = key} end}
local function roles(input) return {a = input:case{{nn(input.c).name:eq("one"), nn(input.d).name}}, b = input:case{{nn(input.d).name:eq("one"), nn(input.c).name}}} end
return report(P, s, roles, {"a", "b"}, {{}, {"a"}, {"b"}, {"a", "b"}}, M)
