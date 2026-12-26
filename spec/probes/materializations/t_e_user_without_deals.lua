local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
tq.set_default_namespace(n)
n.User = tq.dimension{key = tq.Integer}
local User = n.User:with_namespace(n)
User.identifier = User.id.key[1]
User:declare("country", tq.String | nil)
n.Deal = tq.dimension{key = tq.Integer}
local Deal = n.Deal:with_namespace(n)
Deal.identifier = Deal.id.key[1]
Deal:declare("buyer", n.User | nil)
Deal:declare("amount", tq.Number | nil)
Deal:declare("day", tq.String)
Deal:declare("country", tq.String | nil)
Deal:declare("paid", tq.Bool)
n.Report = tq.dimension{key = tq.Integer}
local Report = n.Report:with_namespace(n)
Report.identifier = Report.id.key[1]
Report:declare("day", tq.String)
Report:declare("country", tq.String | nil)
local u = n.User:materialized_as{database = "fixture", table = "MT_USERS"}
u.ID = User.id.key[1]
u.COUNTRY = User.country
w.USERS = u
User:require_storage{from = {w.USERS}}
local d = n.Deal:materialized_as{database = "fixture", table = "MT_DEALS"}
d.ID = Deal.id.key[1]
d.BUYER_ID = Deal.buyer.id.key[1]
d.AMOUNT = Deal.amount
d.DAY = Deal.day
d.COUNTRY = Deal.country
d.PAID = Deal.paid
w.DEALS = d
local r = n.Report:materialized_as{database = "fixture", table = "MT_REPORT"}
r.ID = Report.id.key[1]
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
local B = Deal.buyer:image()
B.spent = Deal.amount:sum{by = Deal.buyer}
n.Buyers = B
local Buyers = n.Buyers:with_namespace(n)
local b = n.Buyers:materialized_as{database = "fixture", table = "MT_BUYERS"}
b.BUYER_ID = Buyers.id.key[1]
b.REVENUE = Buyers.spent
w.BUYERS = b
-- The view promises only what BUYERS stores (not User.country).
n.Buyers:with_namespace(n:only{"identifier", "spent"}):require_storage{from = {w.BUYERS}}
User.revenue = Deal.amount:sum{by = Deal.buyer}
-- The sum by buyer, published on User, read on every user: the stage is
-- BUYERS. User 3's deal has no amount (null); user 4 has no deals and no
-- row (null) and stays a row.
local o = n.User:with_namespace(O)
o.identifier = User.id.key[1]
o.revenue = User.revenue
return o
