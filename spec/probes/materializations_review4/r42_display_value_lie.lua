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
local u = n.User:materialized_as{database = "fixture", table = "R_USERS"}
u.ID = User.id.key[1]
u.COUNTRY = User.country
w.USERS = u
User:require_storage{from = {w.USERS}}
local d = n.Deal:materialized_as{database = "fixture", table = "R_DEALS"}
d.ID = Deal.id.key[1]
d.BUYER_ID = Deal.buyer.id.key[1]
d.AMOUNT = Deal.amount
d.DAY = Deal.day
d.COUNTRY = Deal.country
d.PAID = Deal.paid
w.DEALS = d
Deal:require_storage{from = {w.DEALS}}
local r = n.Report:materialized_as{database = "fixture", table = "R_REPORT"}
r.ID = Report.id.key[1]
r.DAY = Report.day
r.COUNTRY = Report.country
w.REPORT = r
Report:require_storage{from = {w.REPORT}}
n.Paid = n.Deal:filter(Deal.paid)
local Paid = n.Paid:with_namespace(n)
local key = tq.tuple{day = Deal.day, country = Deal.country}
local at = tq.tuple{day = Report.day, country = Report.country}
local revenue = Deal.amount:sum{by = key}
local deals = n.Deal:count{by = key}
local maxa = Deal.amount:max{by = key}
local Days = key:image()
Days.revenue = revenue
Days.deals = deals
Days.max_amount = maxa
n.Daily = Days
local Daily = n.Daily:with_namespace(n)
local function daily(tbl, cols, optional)
  local t = n.Daily:materialized_as{database = "fixture", table = tbl, optional = optional}
  t.DAY = Daily.day
  t.COUNTRY = Daily.country
  for c, m in pairs(cols) do t[c] = Daily[m] end
  w[tbl] = t
  return t
end
local ALL = {REVENUE = "revenue", DEALS = "deals", MAXA = "max_amount"}
local Bi = Deal.buyer:image()
Bi.spent = Deal.amount:sum{by = Deal.buyer}
n.Buyers = Bi
local Buyers = n.Buyers:with_namespace(n)
local bt = n.Buyers:materialized_as{database = "fixture", table = "R_BUYERS_LIE"}
bt.BUYER_ID = Buyers.id.key[1]
bt.REVENUE = Buyers.spent
w.BUYERS = bt
n.Buyers:with_namespace(n:only{"identifier", "spent"}):require_storage{from = {w.BUYERS}}
User.total_spent = Deal.amount:sum{by = Deal.buyer}
local o = n.Deal:with_namespace(O)
o.identifier = Deal.id.key[1]
o.buyer = Deal.buyer.total_spent
return o
