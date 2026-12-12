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
local u = n.User:materialized_as{database = "fixture", table = "R_USERS"}
u.ID = User.id
u.COUNTRY = User.country
w.USERS = u
User:require_storage{from = {w.USERS}}
local d = n.Deal:materialized_as{database = "fixture", table = "R_DEALS"}
d.ID = Deal.id
d.BUYER_ID = Deal.buyer.id
d.AMOUNT = Deal.amount
d.DAY = Deal.day
d.COUNTRY = Deal.country
d.PAID = Deal.paid
w.DEALS = d
Deal:require_storage{from = {w.DEALS}}
local r = n.Report:materialized_as{database = "fixture", table = "R_REPORT"}
r.ID = Report.id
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
local BC = Deal.buyer.country:image{"country"}
BC.bc_revenue = Deal.amount:sum{by = Deal.buyer.country}
n.BuyerCountries = BC
local BCV = n.BuyerCountries:with_namespace(n)
local bct = n.BuyerCountries:materialized_as{database = "fixture", table = "R_BCOUNTRY"}
bct.COUNTRY = BCV.country
bct.REVENUE = BCV.bc_revenue
w.BCT = bct
n.BuyerCountries:require_storage{from = {w.BCT}}
local o = n.User:with_namespace(O)
o.id = User.id
o.r = Deal.amount:sum{by = Deal.buyer.country}:at(User.country)
return o
