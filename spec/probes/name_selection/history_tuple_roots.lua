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
First:declare("item", tq.product{who = Gift, n = tq.Integer})
Second:declare("item", tq.product{who = Toy, n = tq.Integer})
s.First, s.Second, s.Deleted = First, Second, Deleted
s.Past = tq.one_of{First, Second, Deleted}
local Past = s.Past
local t1 = tq.catalog{schema = First, rows = {{ID = 1, REVISION = 1, WHO = 5, N = 50}}}
t1.ID = First.key.id.key[1]
t1.REVISION = First.revision
t1.WHO = First.item.who.id.key[1]
t1.N = First.item.n
dwh.FIRST = t1
local t2 = tq.catalog{schema = Second, rows = {{ID = 1, REVISION = 2, WHO = 2, N = 20}}}
t2.ID = Second.key.id.key[1]
t2.REVISION = Second.revision
t2.WHO = Second.item.who.id.key[1]
t2.N = Second.item.n
dwh.SECOND = t2
local t3 = tq.catalog{schema = Deleted, rows = {{ID = 1, REVISION = 3}}}
t3.ID = Deleted.key.id.key[1]
t3.REVISION = Deleted.revision
dwh.DELETED = t3
local O = tq.file_namespace("output")
-- The same role refers to different roots inside the tuples of the two
-- branches: the role is a reference to either root.
local out = Past:with_namespace(O)
out.key = Past.key.id.key[1]
out.revision = Past.revision
out.n = Past.item.n
out.label = Past.item.who.label
return out
