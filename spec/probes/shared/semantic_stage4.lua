local factory = tq.namespace("semantic_stage4")

local function model()
  local data = tq.namespace("growth_data")
  data.Row = tq.dimension{key = tq.Integer}
  local row = data.Row:with_namespace(data)
  row.identifier = row.id.key[1]

  return data, row
end

function factory.deep(n)
  local _, row = model()
  local value = row.id.key[1]
  for i = 1, n do
    value = tq.tuple(row.id.key[1] + i, value)
  end
  row.deep = value
end

function factory.filters(n)
  local data, row = model()
  local part = data.Row
  for i = 1, n do
    part = part:filter(row.id.key[1]:ne(i))
  end
  data.Part = part
end

function factory.unions(n)
  local data, row = model()
  local parts = {}
  for i = 1, n do
    parts[i] = data.Row:filter(row.id.key[1]:eq(i))
  end
  local joined = parts[1]
  for i = 2, n do
    joined = tq.one_of{joined, parts[i]}
  end
  data.Parts = joined
end

function factory.inverse(n)
  local data, row = model()
  local value = row.id.key[1]
  for _ = 1, n do
    value = value + 1
  end
  local stored = tq.catalog{schema = data.Row, rows = {{CODE = n + 3}}}
  stored.CODE = value
  data.Rows = stored
  row:require_storage{from = {data.Rows}}
  return row
end

function factory.case(n)
  local data, row = model()
  local stored = tq.catalog{schema = data.Row, rows = {{ID = 3}, {ID = n + 1}}}
  stored.ID = row.id.key[1]
  data.Rows = stored
  row:require_storage{from = {data.Rows}}
  local arms = {default = 0}
  for i = 1, n do
    arms[i] = {row.id.key[1]:eq(i), i * 2}
  end
  row.choice = data.Row:case(arms)
  return row
end

function factory.filtered_case(n)
  local data, row = model()
  local part = data.Row
  for i = 1, n do part = part:filter(row.id.key[1]:ne(1000 + i)) end
  data.Part = part
  local stored = tq.catalog{schema = data.Row, rows = {{ID = 1}, {ID = n}}}
  stored.ID = row.id.key[1]
  data.Rows = stored
  row:require_storage{from = {data.Rows}}
  local arms = {default = 0}
  for i = 1, n do arms[i] = {row.id.key[1]:eq(i), i * 2} end
  local out = data.Part:with_namespace(tq.file_namespace("output"))
  out.identifier = row.id.key[1]
  out.value = data.Part:case(arms)
  return out
end

function factory.pair_case(n)
  local data, row = model()
  row:declare("code", tq.Integer | nil)
  local stored = tq.catalog{schema = data.Row, rows = {
    {ID = 1, CODE = 0}, {ID = 2, CODE = 1}, {ID = 3, CODE = 2},
    {ID = 4}, {ID = 5, CODE = 500}, {ID = 6, CODE = 3},
  }}
  stored.ID = row.id.key[1]
  stored.CODE = row.code
  data.Rows = stored
  row:require_storage{from = {data.Rows}}
  local arms = {default = "none"}
  for i = 0, n - 1 do arms[i + 1] = {row.code:is(2 * i, 2 * i + 1), "p" .. i} end
  local out = data.Row:with_namespace(tq.file_namespace("output"))
  out.identifier = row.id.key[1]
  out.value = data.Row:case(arms)
  return out
end
