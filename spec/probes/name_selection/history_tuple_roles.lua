local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
s.Gift = tq.dimension{key = tq.Integer}
local Gift = s.Gift
Gift:declare("label", tq.String)
local g = tq.catalog{schema = Gift, rows = {{ID = 1, LABEL = "one"}, {ID = 5, LABEL = "five"}}}
g.ID = Gift.id.key[1]
g.LABEL = Gift.label
dwh.GIFT = g
s.Toy = tq.dimension{key = tq.Integer}
local Toy = s.Toy
Toy:declare("label", tq.String)
local y = tq.catalog{schema = Toy, rows = {{ID = 1, LABEL = "toy one"}, {ID = 2, LABEL = "toy two"}}}
y.ID = Toy.id.key[1]
y.LABEL = Toy.label
dwh.TOY = y
local State = tq.history{id = tq.Integer, revision = tq.Integer}
local First, Second = State(1), State(2)
local Deleted = State("deleted")
First:declare("item", tq.product{count = tq.Integer, word = tq.String})
Second:declare("item", tq.product{size = tq.Integer, word = tq.String})
s.First, s.Second, s.Deleted = First, Second, Deleted
s.Past = tq.one_of{First, Second, Deleted}
local Past = s.Past
local t1 = tq.catalog{schema = First, rows = {{ID = 1, REVISION = 1, N = 5, WORD = "five"}}}
t1.ID = First.key.id.key[1]
t1.REVISION = First.revision
t1.N = First.item.count
t1.WORD = First.item.word
dwh.FIRST = t1
local t2 = tq.catalog{schema = Second, rows = {{ID = 1, REVISION = 2, N = 6, WORD = "six"}}}
t2.ID = Second.key.id.key[1]
t2.REVISION = Second.revision
t2.N = Second.item.size
t2.WORD = Second.item.word
dwh.SECOND = t2
local t3 = tq.catalog{schema = Deleted, rows = {{ID = 1, REVISION = 3}}}
t3.ID = Deleted.key.id.key[1]
t3.REVISION = Deleted.revision
dwh.DELETED = t3
local O = tq.file_namespace("output")
-- The tuples of the two branches name their first role differently. The
-- shared role is read on the whole history. A test of the version narrows
-- the projection to the tuple of that branch.
local out = Past:with_namespace(O)
out.key = Past.key.id.key[1]
out.revision = Past.revision
out.word = Past.item.word
out.counted = Past.version:eq(1):choose(Past.item, nil)
out.sized = Past.version:eq(2):choose(Past.item, nil)
return out
