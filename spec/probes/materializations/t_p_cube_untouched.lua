local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
tq.set_default_namespace(n)
n.User = tq.dimension()
local User = n.User:with_namespace(n)
User:declare("id", tq.Integer, {inverse = true})
User:declare("country", tq.String | nil)
n.Deal = tq.dimension()
local Deal = n.Deal:with_namespace(n)
Deal:declare("id", tq.Integer, {inverse = true})
Deal:declare("buyer", n.User | nil)
Deal:declare("amount", tq.Number | nil)
Deal:declare("day", tq.String)
Deal:declare("country", tq.String | nil)
Deal:declare("paid", tq.Bool)
n.Report = tq.dimension()
local Report = n.Report:with_namespace(n)
Report:declare("id", tq.Integer, {inverse = true})
Report:declare("day", tq.String)
Report:declare("country", tq.String | nil)
local u = n.User:materialized_as{database = "fixture", table = "MT_USERS"}
u.ID = User.id
u.COUNTRY = User.country
w.USERS = u
User:require_storage{from = {w.USERS}}
local d = n.Deal:materialized_as{database = "fixture", table = "MT_DEALS"}
d.ID = Deal.id
d.BUYER_ID = Deal.buyer.id
d.AMOUNT = Deal.amount
d.DAY = Deal.day
d.COUNTRY = Deal.country
d.PAID = Deal.paid
w.DEALS = d
local r = n.Report:materialized_as{database = "fixture", table = "MT_REPORT"}
r.ID = Report.id
r.DAY = Report.day
r.COUNTRY = Report.country
w.REPORT = r
Report:require_storage{from = {w.REPORT}}
-- The daily image: groups of deals by (day, country); a tuple with a null
-- country is a fact.
local key = tq.tuple{day = Deal.day, country = Deal.country}
local Days = key:image()
Days.revenue = Deal.amount:sum{by = key}
Days.deals = n.Deal:count{by = key}
Days.n_amount = Deal.amount:count{by = key}
Days.avg_amount = Deal.amount:avg{by = key}
Days.min_amount = Deal.amount:min{by = key}
Days.max_amount = Deal.amount:max{by = key}
Days.buyers = Deal.buyer:uniq{by = key}
n.Daily = Days
local Daily = n.Daily:with_namespace(n)
-- A table of the image storing the key and the given measures.
local function daily(table, measures, optional)
  local t = n.Daily:materialized_as{database = "fixture", table = table, optional = optional}
  t.DAY = Daily.day
  t.COUNTRY = Daily.country
  for column, measure in pairs(measures) do
    t[column] = Daily[measure]
  end
  return t
end
-- The group of a report row.
local at = tq.tuple{day = Report.day, country = Report.country}
local revenue = Deal.amount:sum{by = key}
Deal:require_storage{from = {w.DEALS}}
local report = tq.use("probe_cube").build
local cube = report(n.Deal, n, function(x) return {country = x.country} end, {"country"}, {{"country"}},
  {revenue = function(input, by) return input.amount:sum{by = by} end})
n.Cube = cube
local Cube = n.Cube:with_namespace(n)
local c = n.Cube:materialized_as{database = "fixture", table = "MT_CUBE"}
c.LEVEL = Cube.level
c.COUNTRY = Cube.country
c.REVENUE = Cube.revenue
w.CUBE = c
n.Cube:require_storage{from = {w.CUBE}}
-- A cube table is a record of the union of its levels: a level's stage is
-- not matched to it (only an image's own record serves a stage), so cubes
-- read as before: enumerating the cube reads CUBE.
return n.Cube:with_namespace(n)
