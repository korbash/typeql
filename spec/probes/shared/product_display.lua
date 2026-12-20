local probes = tq.namespace("product_display_probes")

function probes.base(fields, name, key, label)
    fields[name] = tq.dimension{key = tq.Integer}
    local raw = fields[name]
    local view = raw:with_namespace(fields)
    view.key = view.id.key[1]
    if label ~= nil then view.identifier = label; raw._value = view.identifier end
    local table = tq.catalog{schema = raw, rows = {{KEY = key}}}
    table.KEY = view.id.key[1]
    fields[name .. "s"] = table
    view:require_storage{from = {fields[name .. "s"]}}
    return raw, view
end

function probes.product(fields, missing_id)
    local A = probes.base(fields, "A", 11, 101)
    local label
    if not missing_id then label = "bee" end
    local B = probes.base(fields, "B", 22, label)
    local C = probes.base(fields, "C", 33, 303)
    fields.Product = A * B * C
    local product = fields.Product
    local view = product:with_namespace(fields)
    view.triple = tq.tuple(product[1], product[2], product[3]):as_type(product)
    return product
end
