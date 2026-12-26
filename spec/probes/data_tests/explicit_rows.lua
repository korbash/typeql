-- A table with an explicit key and a condition on rows given by
-- t:with_inverse: rows of kind "skip" are not facts, so their repeated or
-- missing key and their NULL are not violations.
local n = tq.namespace("n")
local w = tq.namespace("w")
tq.use(n)
n.Event = tq.dimension{key = tq.Integer}
local Event = n.Event:with_namespace(n)
Event.identifier = Event.id.key[1]
Event:declare("kind", tq.String)
Event:declare("code", tq.String)
Event:declare("amount", tq.Number | nil)
local t = n.Event:materialized_as{database = "fixture", table = "DT_EVENTS", key = {"ID"}}
t.ID = Event.id.key[1]
t.KIND = Event.kind
t.CODE = Event.code
t.AMOUNT = Event.amount
t:with_inverse(function(r) return r:filter(r.KIND:ne("skip")) end)
w.EVENTS = t
Event:require_storage{from = {w.EVENTS}}
n.Note = tq.dimension{key = tq.Integer}
local Note = n.Note:with_namespace(n)
Note.identifier = Note.id.key[1]
local notes = tq.catalog{schema = n.Note, rows = {{ID = 1}}}
notes.ID = Note.id.key[1]
w.NOTES = notes
return n.Note
