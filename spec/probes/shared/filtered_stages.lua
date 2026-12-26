local support = tq.use("probe_support")
local fields = tq.namespace("filtered_stage_fields")
local storage = tq.file_namespace("storage")
local output = tq.file_namespace("output")
tq.use(fields)
tq.set_default_namespace(fields)
local base = support.build(fields, storage)

tq.namespace("filtered_stage_probes").build = function(kind)
  local Person, p = base("Person", tq.Integer, {credit = tq.Integer | nil}, {
    {ID = 1, CREDIT = 20}, {ID = 2, CREDIT = 50}, {ID = 3}, {ID = 4, CREDIT = 70},
  })
  local Deal, d = base("Deal", tq.Integer, {
    bk = tq.Integer | nil, amt = tq.Integer | nil, g = tq.Integer | nil,
  }, {
    {ID = 1, BK = 1, AMT = 10, G = 1}, {ID = 2, BK = 2, AMT = 5, G = 1},
    {ID = 3, AMT = 7, G = 2}, {ID = 4, BK = 3, G = 2},
    {ID = 5, BK = 9, AMT = 3}, {ID = 6, BK = 1, AMT = 8, G = 1},
    {ID = 7, BK = 4, AMT = -2, G = 3}, {ID = 8, BK = 2, AMT = 1, G = 2},
  })
  local buyer = p.id.key[1]:inverse(d.bk)
  if kind == "aggregate" then
    fields.Rich = Person:filter(p.credit:gt(30))
    local rich = fields.Rich:with_namespace(fields)
    local out = Person:with_namespace(output)
    out.identifier = p.id.key[1]
    out.a = d.amt:sum{by = rich.id.key[1]:inverse(d.bk)}
    out.b = d.amt:sum{by = buyer}
    return out
  end
  local predicate = d.id.key[1]:ne(2):and_(d.id.key[1]:ne(7))
  if kind == "lookup_window" then
    predicate = buyer:with_namespace(fields).credit:gt(30)
  end
  fields.Selected = Deal:filter(predicate)
  local selected = fields.Selected:with_namespace(fields)
  local full = d.amt:lag{partition_by = d.g, order_by = d.id.key[1]}
  local restricted = selected.amt:lag{partition_by = selected.g, order_by = selected.id.key[1]}
  if kind == "filter_after_window" then
    local out = fields.Selected:with_namespace(output)
    out.identifier = selected.id.key[1]
    out.a = full
    out.b = restricted
    out.c = d.amt:row_number{partition_by = d.g, order_by = d.id.key[1]}
    return out
  end
  local out = Deal:with_namespace(output)
  out.identifier = d.id.key[1]
  out.a = full
  out.b = restricted
  return out
end
