-- t[row.COL] = f and t.COL = f are one slot (semantics 5.3): a key and an
-- injective property stored by single-column full bindings.
local n = tq.namespace("n")
local w = tq.namespace("w")
tq.use(n)
n.User = tq.dimension()
local User = n.User:with_namespace(n)
User:declare("id", tq.Integer, {inverse = true})
User:declare("code", tq.String, {inverse = true})
local u = n.User:materialized_as{database = "fixture", table = "RV_S_USERS"}
local row = u:row{UID = tq.Integer, CODE = tq.String}
u[row.UID] = User.id
u[row.CODE] = User.code
w.USERS = u
User:require_storage{from = {w.USERS}}
n.Note = tq.dimension()
local Note = n.Note:with_namespace(n)
Note:declare("id", tq.Integer, {inverse = true})
local notes = tq.catalog{schema = n.Note, rows = {{ID = 1}}}
notes.ID = Note.id
w.NOTES = notes
return n.Note
