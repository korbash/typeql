local ns = tq.use("union_tuple_stored")
ns.Event = tq.dimension()
local E = ns.Event:with_namespace(ns)
E:declare("id", tq.Integer, {inverse = true})
local key = tq.tuple(tq.tuple(1, true), 5):image()
  | tq.tuple(tq.tuple(2, "true"), 6):image()
  | tq.tuple(tq.tuple(3, false), 7):image()
E:declare("nk", key | nil)
local t = ns.Event:materialized_as{database = "fixture", table = "UNION_TUPLE_KIND", key = {"ID"}}
t.ID = E.id
t.NK = E.nk
ns.Events = t
ns.Event:require_storage{from = {ns.Events}}
local out = ns.Event:with_namespace(tq.file_namespace("output"))
out.id = E.id
out.is_bool = E.nk[1][2]:is(tq.Bool)
out.json = E.nk
out.x12 = E.nk[1][2]
out.x2 = E.nk[2]
return out
