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
local report = require("cube")
local function roles(input) return {a = input:case{{input.c:eq(1), "a"}, {input.c:eq(2), "all"}, default = "z"}, b = input.ok:is_not():choose("all", "none"), c = input.c:is_not()} end
local cube = report(P, s, roles, {"a", "b", "c"}, {{}, {"a"}, {"a", "b"}, {"a", "b", "c"}}, {cnt = function(input, key) return input:count{by = key} end, sm = function(input, key) return input.v:sum{by = key} end})
return cube
