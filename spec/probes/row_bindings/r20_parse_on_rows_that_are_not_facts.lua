local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.User = tq.dimension()
local User = n.User:with_namespace(n)
User:declare("id", tq.Integer, {inverse = true})
n.Deal = tq.dimension()
local Deal = n.Deal:with_namespace(n)
Deal:declare("id", tq.Integer, {inverse = true})
Deal:declare("buyer", n.User)
Deal:declare("amount", tq.Number)
Deal:declare("channel", tq.String | nil)
local u = n.User:materialized_as{database = "fixture", table = "RB_USERS"}
u.ID = User.id
w.USERS = u
User:require_storage{from = {w.USERS}}
-- A parse the column type promises is evaluated on rows the storage inverse
-- excludes too: their text does not parse, the query does not fail.
n.Note = tq.dimension()
local Note = n.Note:with_namespace(n)
Note:declare("id", tq.Integer, {inverse = true})
Note:declare("flag", tq.Integer)
Note:declare("value", tq.Number)
local t = n.Note:materialized_as{database = "fixture", table = "RB_NOTES"}
local row = t:row{N = tq.String(tq.Number)}
t.ID = Note.id
t.FLAG = Note.flag
t[row.N:to_number()] = Note.value
t:with_inverse(function(r) return r:filter(r.FLAG:eq(1):not_()) end)
w.NOTES = t
Note:require_storage{from = {w.NOTES}}
local o = n.Note:with_namespace(O)
o.id = Note.id
o.value = Note.value
return o
