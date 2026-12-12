-- Two parts of Deal in one physical table (KIND a / b), an Event table with
-- t:with_inverse, and a catalog for the returned view.
local n = tq.namespace("n")
local w = tq.namespace("w")
tq.use(n)
n.Deal = tq.dimension()
local Deal = n.Deal:with_namespace(n)
Deal:declare("id", tq.Integer, {inverse = true})
local a, b = tq.value(tq.String, "a"), tq.value(tq.String, "b")
Deal:declare("kind", a | b)
Deal:declare("amount", tq.Number)
local function part(label, name)
  local t = n.Deal:filter(Deal.kind:eq(label)):materialized_as{database = "fixture", table = "RV_F_DEALS"}
  t.ID = Deal.id
  t.KIND = Deal.kind
  t.AMOUNT = Deal.amount
  w[name] = t
  return w[name]
end
Deal:require_storage{from = {part("a", "PA"), part("b", "PB")}}
n.Event = tq.dimension()
local Event = n.Event:with_namespace(n)
Event:declare("id", tq.Integer, {inverse = true})
Event:declare("kind", tq.String)
Event:declare("code", tq.String)
local t = n.Event:materialized_as{database = "fixture", table = "RV_F_EVENTS"}
t.ID = Event.id
t.KIND = Event.kind
t.CODE = Event.code
t:with_inverse(function(r) return r:filter(r.KIND:ne("skip")) end)
w.EVENTS = t
Event:require_storage{from = {w.EVENTS}}
n.Note = tq.dimension()
local Note = n.Note:with_namespace(n)
Note:declare("id", tq.Integer, {inverse = true})
local notes = tq.catalog{schema = n.Note, rows = {{ID = 1}}}
notes.ID = Note.id
w.NOTES = notes
return n.Note
