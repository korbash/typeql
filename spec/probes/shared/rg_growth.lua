local fields = tq.namespace("rg_growth_fields")
tq.use(fields)
tq.set_default_namespace(fields)
local base = tq.use("probe_support").build(fields, tq.file_namespace("storage"))

tq.namespace("rg_growth").build = function(family, count)
  local Source, source = base("Source", tq.Integer, {
    code = tq.Integer | nil, weight = tq.Integer | nil, ref = tq.Integer | nil, amount = tq.Integer | nil,
  }, {
    {ID = 1, CODE = 0, WEIGHT = 1, REF = 1, AMOUNT = 3},
    {ID = 2, CODE = 1, WEIGHT = 2, REF = 1, AMOUNT = 4},
    {ID = 3, CODE = 2, WEIGHT = 3, REF = 2, AMOUNT = 5},
    {ID = 4, WEIGHT = 5, AMOUNT = 6},
    {ID = 5, CODE = 500, REF = 1},
    {ID = 6, CODE = 3, WEIGHT = 1, REF = 2, AMOUNT = 7},
  })
  local sets = {}
  for _, name in ipairs{"Alpha", "Beta", "Gamma"} do
    local _, target = base(name, tq.Integer, {}, {{ID = 1}, {ID = 2}})
    sets[#sets + 1] = target
  end
  local function ref(i) return sets[i % #sets + 1].id.key[1]:inverse(source.ref) end
  local out = Source:with_namespace(tq.file_namespace("output"))
  out.identifier = source.id.key[1]
  if family == "pairs" or family == "pairs_interleaved" then
    local codes = {source.code}
    if family == "pairs_interleaved" then
      for _, offset in ipairs{1000, 2000, 3000} do
        codes[#codes + 1] = source.code + offset
      end
    end
    local branches = {}
    for i = 0, count - 1 do
      local position = i % #codes + 1
      local first = 2 * i + (position - 1) * 1000
      branches[i + 1] = {codes[position]:is(first, first + 1), "p" .. i}
    end
    branches.default = "none"
    out.value = Source:case(branches)
  else
    local value = Source:case{{source.code:eq(0), ref(0)}, {source.code:eq(1), ref(1)}}
    for i = 2, count - 1 do
      value = value:coalesce(Source:case{{source.code:eq(i), ref(i)}})
    end
    out.total = Source:count{by = value}:at(value)
  end
  return out
end
