local fields = tq.namespace("case_restriction_fields")
tq.use(fields)
tq.set_default_namespace(fields)
local base = tq.use("probe_support").build(fields, tq.file_namespace("storage"))

tq.namespace("case_restriction_probes").build = function(readers)
  local Source, source = base("Source", tq.Integer, {}, {{ID=1}, {ID=5}, {ID=10}, {ID=13}})
  local function tagged(label, payload)
    return tq.tuple{tag = label, value = payload}
  end
  local alternatives = {default = tagged("other", source.id.key[1])}
  for index = 1, 12 do
    alternatives[index] = {source.id.key[1]:is(index), tagged("item" .. index, source.id.key[1] + index)}
  end
  local selected = Source:case(alternatives)
  local sum = source.id.key[1]:literal(0, tq.Integer)
  -- The predicates and their tuple types stay fixed as readers grow.
  for reader = 1, readers do
    local branches = {default = source.id.key[1] + reader}
    for tag = 1, 6 do
      branches[tag] = {selected.tag:is("item" .. tag), selected.value + reader * 2}
    end
    sum = sum + Source:case(branches)
  end
  local out = Source:with_namespace(tq.file_namespace("output"))
  out.identifier = source.id.key[1]
  out.value = sum
  return out
end
