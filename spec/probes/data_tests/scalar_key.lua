-- One table of users: a key inferred from one column, columns typed by the
-- formula (short bindings) and by t:row, a full binding, and an injective
-- property stored outside the key. Its data tests find the violators.
local n = tq.namespace("n")
local w = tq.namespace("w")
tq.use(n)
n.User = tq.dimension{key = tq.Integer}
local User = n.User:with_namespace(n)
User.identifier = User.id.key[1]
User:declare("email", tq.String, {inverse = true})
User:declare("born", tq.String(tq.Date))
User:declare("rate", tq.NonZeroNumber)
User:declare("level", tq.Number)
local u = n.User:materialized_as{database = "fixture", table = "DT_USERS"}
local row = u:row{RATE = tq.NonZeroNumber, LEVEL = tq.Integer | nil}
u.ID = User.id.key[1]
u.EMAIL = User.email
u.BORN = User.born
u.RATE = User.rate
u[row.LEVEL:coalesce(0)] = User.level
w.USERS = u
User:require_storage{from = {w.USERS}}
-- The returned view reads a catalog: the dirty table has no defined rows.
n.Note = tq.dimension{key = tq.Integer}
local Note = n.Note:with_namespace(n)
Note.identifier = Note.id.key[1]
local notes = tq.catalog{schema = n.Note, rows = {{ID = 1}, {ID = 2}}}
notes.ID = Note.id.key[1]
w.NOTES = notes
return n.Note
