local support = tq.use("probe_support")
local cube = tq.use("probe_cube")
local data = tq.namespace("sql_role_path_fields")
tq.use(data)
tq.set_default_namespace(data)
local base = support.build(data, tq.file_namespace("storage"))
local probes = tq.namespace("sql_role_path_probes")

function probes.build(mode)
  local observations = {}
  for index = 1, 8 do
    observations[index] = {ID = index, A = 1, B = 2, C = 3, D = 4}
  end
  local Q, row = base("Q", tq.Integer, {
    a = tq.Integer, b = tq.Integer, c = tq.Integer, d = tq.Integer,
  }, observations)
  local flat = tq.tuple(row.a, row.b, row.c)
  local left = tq.tuple(tq.tuple(row.a, row.b), row.c)
  local right = tq.tuple(row.a, tq.tuple(row.b, row.c))
  local four = tq.tuple(row.a, row.b, row.c, row.d)
  local named = tq.tuple{a = row.a, b = row.b, c = row.c}

  if mode == "cube" then
    local function axes(input)
      return {
        flat = tq.tuple(input.a, input.b, input.c),
        nested = tq.tuple(tq.tuple(input.a, input.b), input.c),
      }
    end
    return cube.build(Q, data, axes, {"flat", "nested"},
      {{}, {"flat"}, {"nested"}, {"flat", "nested"}}, {
      n = function(input, key) return input:count{by = key} end,
    })
  end

  if mode == "union_images" then
    return tq.one_of{flat:image(), left:image(), right:image(), four:image(), named:image()}
  end

  local key = Q:case{
    {row.id.key[1]:is(1, 6), flat},
    {row.id.key[1]:is(2, 7), left},
    {row.id.key[1]:is(3, 8), right},
    {row.id.key[1]:eq(4), four},
    default = named,
  }
  if mode == "coalesce" then
    local first = Q:case{{row.id.key[1]:is(1, 6), left}}
    key = first:coalesce(key)
  elseif mode == "references" then
    local _, a = base("A", tq.Integer, {}, {{ID = 1}})
    local _, b = base("B", tq.Integer, {}, {{ID = 1}})
    local party = Q:case{{row.id.key[1]:lte(4), a.id.key[1]:inverse(row.a)}, default = b.id.key[1]:inverse(row.a)}
    key = tq.tuple(row.a, party, row.c)
  end

  local count = Q:count{by = key}
  if mode == "image" then
    local groups = key:image()
    groups.n = count
    return groups
  end
  local out = Q:with_namespace(tq.file_namespace("output"))
  out.identifier = row.id.key[1]
  out.n = count:at(key)
  out.key = key
  out.previous = row.id.key[1]:lag{partition_by = key, order_by = row.id.key[1]}
  if mode == "compare" then
    out.flat = key:eq(flat)
    out.named = key:eq(named)
    out.selected = Q:case{
      {key:eq(left), "left"}, {key:eq(right), "right"}, {key:eq(four), "four"},
      {key:eq(flat), "flat"}, default = "named",
    }
  end
  return out
end
