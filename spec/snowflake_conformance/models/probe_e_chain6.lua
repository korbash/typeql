local tq = require('typeql')
local seed = require("probe_rows")
local s = tq.namespace('s')
tq.use(s)
tq.set_default_namespace(s)
local dwh = tq.namespace('dwh')
s.Node = tq.dimension()
local Node = s.Node
Node:declare('id', tq.Integer, {inverse=true}); Node:declare('parent', Node | nil); Node:declare('name', tq.String)
local t = tq.catalog{schema = Node, rows = seed.NODES}; t.ID = t.id; t.PARENT_ID = t.parent.id; t.NAME = t.name; dwh.NODES = t
Node:from{dwh.NODES}
local v = Node:with_namespace(tq.file_namespace('o'))
local e = Node
e = e.parent
e = e.parent
e = e.parent
e = e.parent
e = e.parent
e = e.parent
v.anc = e.name
return v
