-- Conjunctions of presence tests and a comparison guarded by presence.
local ns = tq.file_namespace("model")
ns.Order = tq.dimension()
local order = ns.Order:with_namespace(ns)
order:declare("id", tq.Integer, {inverse = true})
order:declare("status", tq.String | nil)
order:declare("paid", tq.Integer | nil)
order:declare("refund", tq.Integer | nil)
local t = tq.catalog{schema = ns.Order, rows = {
  {ID = 1, STATUS = "done", PAID = 10},
  {ID = 2, STATUS = "done", PAID = 10, REFUND = 3},
  {ID = 3, STATUS = "open", PAID = 5},
  {ID = 4, PAID = 7},
  {ID = 5, STATUS = "done"},
}}
t.ID = order.id
t.STATUS = order.status
t.PAID = order.paid
t.REFUND = order.refund
ns.ORDERS = t
order:require_storage{from = {ns.ORDERS}}
local out = ns.Order:with_namespace(tq.file_namespace("output"))
out.id = order.id
out.settled = order.status:eq("done"):and_(order.paid:is_not()):and_(order.refund:is_not():not_())
out.nested = ns.Order:case{
  {order.status:is_not(), ns.Order:case{{order.paid:is_not(), order.status:eq("done")}, default = false}},
  default = false,
}
out.either = order.paid:is_not():or_(order.refund:is_not())
return out
