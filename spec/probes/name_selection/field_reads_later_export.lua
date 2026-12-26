local shop = tq.namespace("shop")
local people = tq.namespace("people")
local dwh = tq.namespace("dwh")
shop.Order = tq.dimension{key = tq.Integer}
local Order = shop.Order:with_namespace(shop)
Order:declare("paid_at", tq.Integer | nil)
Order:declare("buyer_code", tq.String)
local t = tq.catalog{schema = shop.Order, rows = {
  {ID = 1, PAID_AT = 5, BUYER = "ann"},
  {ID = 2, BUYER = "bob"},
  {ID = 3, PAID_AT = 7, BUYER = "zed"}}}
t.ID = Order.id.key[1]
t.PAID_AT = Order.paid_at
t.BUYER = Order.buyer_code
dwh.ORDERS = t
-- `people.User` is exported by a module that runs after this file. A field
-- prepared on a local set reads it; publishing the set with its fields must
-- follow the export exactly like the field itself does.
local paid = Order.paid_at:defined()
paid.buyer = people.User.id.key[1]:inverse(paid:with_namespace(shop).buyer_code)
shop:with_fields_in(shop).Paid = paid
local O = tq.file_namespace("output")
local out = shop.Paid:with_namespace(O)
out.code = shop.Paid.id.key[1]
out.name = shop.Paid:with_namespace(shop).buyer:with_namespace(people).name
return out
