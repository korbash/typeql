local ns = tq.use("r2_stored")
ns.Event = tq.dimension()
local E = ns.Event:with_namespace(ns)
local nested = tq.tuple(tq.tuple(2, "b"), false):image()
E:declare("id", tq.Integer, {inverse = true})
E:declare("flat_key", tq.product(tq.Integer, tq.String | nil, tq.Bool) | nil)
E:declare("mixed_key", tq.product(tq.Integer, tq.String, tq.Bool | tq.String) | nil)
E:declare("nested_key", nested | nil)
E:declare("pair_key", tq.product(tq.Integer, tq.String) | nil)
local t = ns.Event:materialized_as{database = "fixture", table = "R2_COMPOSITE", key = {"ID"}}
t.ID = E.id
t.FLAT = E.flat_key
t.MIXED = E.mixed_key
t.NESTED = E.nested_key
t.PAIR = E.pair_key
ns.Events = t
ns.Event:require_storage{from = {ns.Events}}
local out = ns.Event:with_namespace(tq.file_namespace("output"))
out.id = E.id
out.flat_json = E.flat_key
out.flat_second = E.flat_key[2]
out.flat_third = E.flat_key[3]
out.mixed_json = E.mixed_key
out.nested_json = E.nested_key
out.nested_second = E.nested_key[1][2]
out.pair_json = E.pair_key
out.pair_second = E.pair_key[2]
return out
