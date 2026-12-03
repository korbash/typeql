local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w9")(s, dwh)
local P, p, cal = W.P, W.p, W.cal
local report = require("cube")
local function roles(input) return {a = input.c, b = input.ok} end
local M = {cnt = function(input, key) return input:count{by = key} end,
  sm = function(input, key) return input.v:sum{by = key} end,
  mx = function(input, key) return input.v:max{by = key} end}
local function r2(input) return {a = input.ok:choose(cal.id:inverse(input.ds:to_date()):with_namespace(s).name, tq.unit), b = input.c} end
return report(P:filter(p.c:is(1, 2)), s, r2, {"a", "b"}, {{}, {"b"}, {"a", "b"}}, M)
