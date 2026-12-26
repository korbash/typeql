local fields = tq.namespace("literal_case_fields")
tq.use(fields)
tq.set_default_namespace(fields)
local base = tq.use("probe_support").build(fields, tq.file_namespace("storage"))

tq.namespace("literal_case_probes").build = function(family, count)
  local Source, source = base("Source", tq.Integer, {
    code = tq.Integer | nil, amount = tq.Integer | nil, weight = tq.Integer | nil,
    ref = tq.Integer | nil,
  }, {
    {ID = 1, CODE = 0, AMOUNT = 12, WEIGHT = 2, REF = 1},
    {ID = 2, CODE = 1, AMOUNT = 12, WEIGHT = 2, REF = 1},
    {ID = 3, CODE = 2, AMOUNT = 12, WEIGHT = 2, REF = 1},
    {ID = 4, AMOUNT = 5},
    {ID = 5, CODE = 500, AMOUNT = 8},
    {ID = 6, CODE = 0, AMOUNT = 12, WEIGHT = 2, REF = 1},
    {ID = 7, CODE = 1, REF = 9},
  })
  local references = {}
  if family == "ualts_ref" then
    for _, name in ipairs{"Alpha", "Beta", "Gamma"} do
      local _, target = base(name, tq.Integer, {}, {{ID = 1}})
      references[#references + 1] = target.id.key[1]:inverse(source.ref)
    end
  end
  local branches = {}
  local computed_default = family == "formula_default" or family == "repeated"
    or family == "mixed_tests" or family == "alternating"
  if computed_default then
    for index = 0, count - 1 do
      local test
      local value = index + 10
      if family == "repeated" then
        test = source.code:eq(math.floor(index / 2))
      elseif family == "mixed_tests" and index % 2 == 1 then
        test = source.code:is(index)
      elseif family == "alternating" and index % 2 == 1 then
        test = source.weight:is(index + 1)
        value = index + 22
      else
        test = source.code:eq(index)
      end
      branches[index + 1] = {test, value}
    end
    branches.default = source.code + source.amount:coalesce(500)
    local out = Source:with_namespace(tq.file_namespace("output"))
    out.identifier = source.id.key[1]
    out.value = Source:case(branches)
    return out
  end
  for index = 0, count - 1 do
    local value
    if family == "eqmap" then
      value = "label" .. index
    elseif family == "ucol" then
      value = tq.tuple{a = source.amount, b = source.weight}
    elseif family == "ualts" then
      value = tq.tuple{a = source.amount, b = index}
    else
      value = tq.tuple{a = references[index % #references + 1], b = index}
    end
    branches[index + 1] = {source.code:eq(index), value}
  end
  local value = Source:case(branches)
  local out = Source:with_namespace(tq.file_namespace("output"))
  out.identifier = source.id.key[1]
  if family == "eqmap" then
    out.label = value
  else
    out.total = Source:count{by = value}:at(value)
    if family ~= "ualts_ref" then out.tuple = value end
  end
  return out
end
