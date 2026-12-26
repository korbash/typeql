tq.namespace("layout_round2_probes").build = function(output, base, mode)
  local _, a = base("A", tq.Integer, {}, {{ID = 1}})
  local _, b = base("B", tq.Integer, {}, {{ID = 1}})
  local _, c = base("C", tq.Integer, {}, {{ID = 1}})
  local _, number = base("NumberKey", tq.Number, {}, {{ID = 1}, {ID = 1.5}})
  local Sale, row = base("Sale", tq.Integer, {target = tq.Integer | nil, fraction = tq.Number}, {
    {ID = 1, TARGET = 1, FRACTION = 1}, {ID = 2, TARGET = 1, FRACTION = 1},
    {ID = 3, TARGET = 1, FRACTION = 1.5}, {ID = 4, TARGET = 1, FRACTION = 1},
    {ID = 5, FRACTION = 1}, {ID = 6, TARGET = 1, FRACTION = 1},
  })
  local customer = a.id.key[1]:inverse(row.target)
  local account = b.id.key[1]:inverse(row.target)
  local company = c.id.key[1]:inverse(row.target)
  local party = Sale:case{
    {row.id.key[1]:eq(1), "A"}, {row.id.key[1]:eq(2), customer}, {row.id.key[1]:eq(3), account},
    {row.id.key[1]:eq(4), company}, default = customer,
  }
  if mode == "int_number_tuple" or mode == "int_number_image" then
    party = Sale:case{{row.id.key[1]:eq(1), customer}, default = number.id.key[1]:inverse(row.fraction)}
  end
  local bucket = row.id.key[1]:literal("g", tq.String)
  local key = tq.tuple{party = party, bucket = bucket}
  if mode == "tuple_coalesce" then
    local absent = a.id.key[1]:inverse(row.id.key[1]:literal(99, tq.Integer))
    local first = Sale:case{
      {row.id.key[1]:eq(2), tq.tuple{party = account, bucket = bucket}},
      {row.id.key[1]:eq(4), tq.tuple{party = absent, bucket = bucket}},
    }
    key = first:coalesce(key)
  end
  local count = Sale:count{by = key}
  if mode == "image" or mode == "int_number_image" then
    local groups = key:image()
    groups.n = count
    return groups
  end
  local out = Sale:with_namespace(output)
  out.identifier = row.id.key[1]
  out.n = count:at(key)
  if mode == "int_number_tuple" then
    out.key = key
  else
    out.previous = row.id.key[1]:lag{partition_by = key, order_by = row.id.key[1]}
  end
  return out
end
