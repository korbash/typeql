local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local report = require("cube")
local D, d = base("D", tq.Integer, {buyer = tq.String | nil, day = tq.Day | nil, amt = tq.Integer | nil, n = tq.Number | nil}, {
  {ID = 1, BUYER = "ann", DAY = tq.value(tq.Day, "2026-01-01"), AMT = 10, N = 0.5},
  {ID = 2, BUYER = "all", DAY = tq.value(tq.Day, "2026-01-01"), AMT = 5, N = 1.5},
  {ID = 3, BUYER = "ann", DAY = tq.value(tq.Day, "2026-01-02"), AMT = 1},
  {ID = 4, DAY = tq.value(tq.Day, "2026-01-01"), AMT = 100},
  {ID = 5, BUYER = "bob", AMT = 7}})
local function roles(input) return {buyer = input.buyer, day = input.day} end
local cube = report(D, s, roles, {"buyer", "day"}, {{}, {"buyer"}, {"day"}, {"buyer", "day"}},
  {total = function(input, key) return input.amt:sum{by = key} end,
   cnt = function(input, key) return input:count{by = key} end,
   av = function(input, key) return input.n:avg{by = key} end})
return cube
