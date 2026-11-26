local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local U, u = base("U", tq.Integer, {city = tq.String | nil}, {
  {ID = 1, CITY = "x"}, {ID = 2, CITY = "x"}, {ID = 3, CITY = "y"}, {ID = 4}, {ID = 5, CITY = "z"}})
local Deal, deal = base("Deal", tq.Integer, {uid = tq.Integer | nil, amt = tq.Integer}, {
  {ID = 10, UID = 1, AMT = 1}, {ID = 11, UID = 1, AMT = 2}, {ID = 12, UID = 2, AMT = 4},
  {ID = 13, UID = 3, AMT = 8}, {ID = 14, UID = 4, AMT = 16}, {ID = 15, AMT = 32}})
local buyer = u.id:inverse(deal.uid)
u.ndeals = Deal:count{by = buyer}
u.spent = deal.amt:sum{by = buyer}
-- histogram: number of users by their deal count (users with no deals have null -> dropped)
local h = u.ndeals:image{"ndeals"}
h.users = U:count{by = u.ndeals}
h.spent = u.spent:sum{by = u.ndeals}
O:with_fields_in(O).H = h
-- by reference property
local c = buyer.city:image{"city"}
c.amt = deal.amt:sum{by = buyer.city}
c.avg_user_spent = u.spent:avg{by = u.city}
O:with_fields_in(O).C = c
return O.H:with_namespace(O)
