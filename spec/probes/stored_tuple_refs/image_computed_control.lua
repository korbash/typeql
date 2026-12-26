local ns = tq.use("stored_computed_role")
local base = tq.use("probe_support").build(ns, tq.file_namespace("storage"))
local A, a = base("A", tq.Integer, {}, {{ID = 1}, {ID = 2}, {ID = 3}})
local tuple = a.id.key[1]:lt(3):choose(tq.tuple(a.id.key[1], a.id.key[1]:eq(1)), nil)
local key = tuple[2]
local image = key:image{"k"}
image.n = A:count{by = key}
return image
