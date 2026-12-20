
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

    n.Target = tq.dimension{key = tq.Integer}
    local target = n.Target:with_namespace(n)
    target:declare("identifier", keys, {inverse = true})
    target.value = target.id.key[1]

    n.Scalar = target:filter(target.identifier.source:eq("scalar"))
    local scalar = n.Scalar:with_namespace(n)
    local left = n.Scalar:materialized_as{database = "fixture", table = "SCALAR", key = {"ID"}}
    left.ID = left.identifier.native
    left.VALUE = target.id.key[1]
    physical.SCALAR = left

    local nested = n.Target:filter(target.identifier.source:eq("nested"))
    local columns = deep and {"BATCH", "LINE", "CODE"} or {"BATCH", "LINE"}
    local right = nested:materialized_as{database = "fixture", table = "NESTED", key = columns}
    right.BATCH = right.identifier.native.batch
    if deep then
        right.LINE = right.identifier.native.detail.line
        right.CODE = right.identifier.native.detail.code
    else
        right.LINE = right.identifier.native.line
    end
    right.VALUE = target.id.key[1]
    physical.NESTED = right

    if third_part then
        local other = n.Target:filter(target.identifier.source:eq("other"))
        local table = other:materialized_as{database = "fixture", table = "OTHER", key = {"ID"}}
        table.ID = table.identifier.native
        table.VALUE = target.id.key[1]
        physical.OTHER = table
        target:require_storage{from = {physical.SCALAR, physical.NESTED, physical.OTHER}}
    else
        target:require_storage{from = {physical.SCALAR, physical.NESTED}}
    end

    n.Probe = tq.dimension{key = tq.Integer}
    local probe = n.Probe:with_namespace(n)
    probe.seq = probe.id.key[1]
    probe:declare("native", tq.Integer)
    probe:declare("tag", tq.String)
    probe:declare("batch", tq.String)
    probe:declare("line", tq.String)
    probe:declare("code", tq.Integer)
    local input = n.Probe:materialized_as{database = "fixture", table = "PROBE", key = {"SEQ"}}
    input.SEQ = probe.id.key[1]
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
            return population.identifier:inverse(tq.tuple{source = source, native = native}):with_namespace(n).value
        end,
        show = function(value)
            local out = probe:with_namespace(physical)
            out.seq = probe.seq
            out.value = value
            return out
        end,
    }
end
