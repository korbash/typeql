
local n = tq.namespace("inverse_shapes")
local physical = tq.file_namespace("physical")
tq.use(n)

tq.namespace("probe_inverse_shapes").build = function(third_part, deep)
    local scalar_key = tq.product{source = tq.value(tq.String, "scalar"), native = tq.Integer}
    local nested_native = tq.product{batch = tq.String, line = tq.String}
    if deep then
        nested_native = tq.product{batch = tq.String, detail = tq.product{line = tq.String, code = tq.Integer}}
    end
    local nested_key = tq.product{source = tq.value(tq.String, "nested"), native = nested_native}
    local keys = scalar_key | nested_key
    if third_part then
        keys = keys | tq.product{source = tq.value(tq.String, "other"), native = tq.Integer}
    end

    n.Target = tq.dimension()
    local target = n.Target:with_namespace(n)
    target:declare("id", keys, {inverse = true})
    target:declare("value", tq.Integer)

    n.Scalar = target:filter(target.id.source:eq("scalar"))
    local scalar = n.Scalar:with_namespace(n)
    local left = n.Scalar:materialized_as{database = "fixture", table = "SCALAR", key = {"ID"}}
    left.ID = left.id.native
    left.VALUE = target.value
    physical.SCALAR = left

    local nested = n.Target:filter(target.id.source:eq("nested"))
    local columns = deep and {"BATCH", "LINE", "CODE"} or {"BATCH", "LINE"}
    local right = nested:materialized_as{database = "fixture", table = "NESTED", key = columns}
    right.BATCH = right.id.native.batch
    if deep then
        right.LINE = right.id.native.detail.line
        right.CODE = right.id.native.detail.code
    else
        right.LINE = right.id.native.line
    end
    right.VALUE = target.value
    physical.NESTED = right

    if third_part then
        local other = n.Target:filter(target.id.source:eq("other"))
        local table = other:materialized_as{database = "fixture", table = "OTHER", key = {"ID"}}
        table.ID = table.id.native
        table.VALUE = target.value
        physical.OTHER = table
        target:require_storage{from = {physical.SCALAR, physical.NESTED, physical.OTHER}}
    else
        target:require_storage{from = {physical.SCALAR, physical.NESTED}}
    end

    n.Probe = tq.dimension()
    local probe = n.Probe:with_namespace(n)
    probe:declare("seq", tq.Integer, {inverse = true})
    probe:declare("native", tq.Integer)
    probe:declare("tag", tq.String)
    probe:declare("batch", tq.String)
    probe:declare("line", tq.String)
    probe:declare("code", tq.Integer)
    local input = n.Probe:materialized_as{database = "fixture", table = "PROBE", key = {"SEQ"}}
    input.SEQ = probe.seq
    input.NATIVE = probe.native
    input.TAG = probe.tag
    input.BATCH = probe.batch
    input.LINE = probe.line
    input.CODE = probe.code
    physical.PROBE = input
    probe:require_storage{from = {physical.PROBE}}

    return {
        probe = probe,
        target = target,
        scalar = scalar,
        lookup = function(population, source, native)
            return population.id:inverse(tq.tuple{source = source, native = native}):with_namespace(n).value
        end,
        show = function(value)
            local out = probe:with_namespace(physical)
            out.seq = probe.seq
            out.value = value
            return out
        end,
    }
end
