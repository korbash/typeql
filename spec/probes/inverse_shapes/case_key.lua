local tq = require("typeql")
local f = require("inverse_shapes")()
local p = f.probe
local key = p:case{
    {p.tag:eq("scalar"), tq.tuple{source = "scalar", native = p.native}},
    {p.tag:eq("nested"), tq.tuple{source = "nested", native = tq.tuple{batch = p.batch, line = p.line}}},
}
return f.show(f.target.id:inverse(key):with_namespace(tq.namespace("inverse_shapes")).value)
