-- A cube filtered on a role: the detailed levels keep that day, the level
-- where the day is rolled up has no such row.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local report = tq.use("probe_cube").build
local O = tq.file_namespace("output")
local Sale, e = base("Sale", tq.Integer, {day = tq.Integer | nil, user = tq.Integer, amount = tq.Integer | nil}, {
  {ID = 1, DAY = 1, USER = 1, AMOUNT = 5}, {ID = 2, DAY = 1, USER = 2, AMOUNT = 7},
  {ID = 3, DAY = 2, USER = 1, AMOUNT = 11}, {ID = 4, DAY = 2, USER = 1},
  {ID = 5, DAY = 2, USER = 2, AMOUNT = 13}, {ID = 6, DAY = 3, USER = 1, AMOUNT = 17}})
local function roles(input) return {day = input.day, user = input.user} end
local measures = {total = function(input, key) return input.amount:sum{by = key} end,
  cnt = function(input, key) return input:count{by = key} end}
local cube = report(Sale, s, roles, {"day", "user"}, {{}, {"user"}, {"day"}, {"day", "user"}}, measures)
O.Rows = cube:filter(cube.day:eq(2))
local out = O.Rows:with_namespace(O)
out.day = cube.day
out.user = cube.user
out.level = cube.level
out.total = cube.total
out.cnt = cube.cnt
return out
