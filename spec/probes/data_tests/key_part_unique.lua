-- An injective property inside an explicit composite key: (CODE, ID) unique
-- does not make ID unique; unique:ID must still be tested.
local n = tq.namespace("n")
local w = tq.namespace("w")
tq.use(n)
n.User = tq.dimension{key = tq.Integer}
local User = n.User:with_namespace(n)
User.identifier = User.id.key[1]
User:declare("code", tq.String)
local u = n.User:materialized_as{database = "fixture", table = "RV_X", key = {"CODE", "ID"}}
u.ID = User.id.key[1]
u.CODE = User.code
w.X = u
User:require_storage{from = {w.X}}
n.Note = tq.dimension{key = tq.Integer}
local Note = n.Note:with_namespace(n)
Note.identifier = Note.id.key[1]
local notes = tq.catalog{schema = n.Note, rows = {{ID = 1}}}
notes.ID = Note.id.key[1]
w.NOTES = notes
return n.Note
