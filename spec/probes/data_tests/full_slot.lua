-- t[row.COL] = f and t.COL = f are one slot (semantics 5.3): a key and an
-- injective property stored by single-column full bindings.
local n = tq.namespace("n")
local w = tq.namespace("w")
tq.use(n)
n.User = tq.dimension{key = tq.Integer}
local User = n.User:with_namespace(n)
User.identifier = User.id.key[1]
User:declare("code", tq.String, {inverse = true})
local u = n.User:materialized_as{database = "fixture", table = "RV_S_USERS"}
local row = u:row{UID = tq.Integer, CODE = tq.String}
u[row.UID] = User.id.key[1]
u[row.CODE] = User.code
w.USERS = u
User:require_storage{from = {w.USERS}}
n.Note = tq.dimension{key = tq.Integer}
local Note = n.Note:with_namespace(n)
Note.identifier = Note.id.key[1]
local notes = tq.catalog{schema = n.Note, rows = {{ID = 1}}}
notes.ID = Note.id.key[1]
w.NOTES = notes
return n.Note
