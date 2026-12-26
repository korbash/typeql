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
First:declare("item", Gift)
Second:declare("item", tq.Integer)
s.First, s.Second, s.Deleted = First, Second, Deleted
s.Past = tq.one_of{First, Second, Deleted}
local Past = s.Past
local t1 = tq.catalog{schema = First, rows = {
  {ID = 1, REVISION = 1, ITEM = 5},
  {ID = 2, REVISION = 1, ITEM = 1}}}
t1.ID = First.key.id.key[1]
t1.REVISION = First.revision
t1.ITEM = First.item.id.key[1]
dwh.FIRST = t1
local t2 = tq.catalog{schema = Second, rows = {{ID = 1, REVISION = 2, ITEM = 5}}}
t2.ID = Second.key.id.key[1]
t2.REVISION = Second.revision
t2.ITEM = Second.item
dwh.SECOND = t2
local t3 = tq.catalog{schema = Deleted, rows = {{ID = 1, REVISION = 3}}}
t3.ID = Deleted.key.id.key[1]
t3.REVISION = Deleted.revision
dwh.DELETED = t3
local O = tq.file_namespace("output")
-- One branch refers to a gift and the other holds a plain number. The
-- branches are disjoint, so the projection has the union of the two types.
-- A test of the version narrows it to the type of that branch.
local out = Past:with_namespace(O)
out.key = Past.key.id.key[1]
out.revision = Past.revision
out.number = Past.version:eq(2):choose(Past.item, nil)
out.label = Past.version:eq(1):choose(Past.item.label, nil)
return out
