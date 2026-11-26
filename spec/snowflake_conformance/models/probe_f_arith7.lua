local tq = require('typeql')
local n = tq.namespace('arith')
local tables = tq.namespace('tables')
n.Order = tq.dimension()
local Order = n.Order:with_namespace(n)
Order:declare('qty', tq.Integer, {inverse = true})
local orders = tq.catalog{schema = n.Order, rows = {
  {QTY = 0}, {QTY = 1}, {QTY = 2}, {QTY = 3}, {QTY = 4},
}}
orders.QTY = Order.qty
tables.ORDERS = orders
Order:from{tables.ORDERS}
local v = n.Order:with_namespace(tq.file_namespace('output'))
local e = Order.qty
e = (e + 1) * (e - 1)
e = (e + 1) * (e - 1)
e = (e + 1) * (e - 1)
e = (e + 1) * (e - 1)
e = (e + 1) * (e - 1)
e = (e + 1) * (e - 1)
v.x = e
return v
