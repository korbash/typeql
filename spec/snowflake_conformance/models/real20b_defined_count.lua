local tq = require("typeql")
local n = tq.namespace("s")
tq.use(n)
n.Entry = tq.dimension()
local Entry = n.Entry:with_namespace(n)
Entry:declare("id", tq.Integer, {inverse = true})
Entry:declare("category", tq.String)
Entry:declare("score", tq.Integer | nil)
local t = tq.catalog{schema = n.Entry, rows = {
  {ID = 1, CATEGORY = "a", SCORE = 0},
  {ID = 2, CATEGORY = "a"},
  {ID = 3, CATEGORY = "b", SCORE = 5},
  {ID = 4, CATEGORY = "c"},
}}
t.ID = Entry.id
t.CATEGORY = Entry.category
t.SCORE = Entry.score
n.ENTRIES = t
n.Entry:from{n.ENTRIES}
local Groups = Entry.category:image{"category"}
Groups.observations = Entry.score:defined():count{by = Entry.category}
return Groups
