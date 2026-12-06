local factory = tq.namespace("semantic_stage4")

local function model()
  local data = tq.namespace("growth_data")
  data.Row = tq.dimension()
  local row = data.Row:with_namespace(data)
  row:declare("id", tq.Integer, {inverse = true})
  return data, row
end

function factory.deep(n)
  local _, row = model()
  local value = row.id
  for i = 1, n do
    value = tq.tuple(row.id + i, value)
  end
  row.deep = value
end

function factory.filters(n)
  local data, row = model()
  local part = data.Row
  for i = 1, n do
    part = part:filter(row.id:ne(i))
  end
  data.Part = part
end

function factory.unions(n)
  local data, row = model()
  local parts = {}
  for i = 1, n do
    parts[i] = data.Row:filter(row.id:eq(i))
  end
  local joined = parts[1]
  for i = 2, n do
    joined = tq.one_of{joined, parts[i]}
  end
  data.Parts = joined
end

function factory.inverse(n)
  local data, row = model()
  local value = row.id
  for _ = 1, n do
    value = value + 1
  end
  local stored = tq.catalog{schema = data.Row, rows = {{CODE = n + 3}}}
  stored.CODE = value
  data.Rows = stored
  row:from{data.Rows}
  return row
end

function factory.case(n)
  local data, row = model()
  local stored = tq.catalog{schema = data.Row, rows = {{ID = 3}, {ID = n + 1}}}
  stored.ID = row.id
  data.Rows = stored
  row:from{data.Rows}
  local arms = {default = 0}
  for i = 1, n do
    arms[i] = {row.id:eq(i), i * 2}
  end
  row.choice = data.Row:case(arms)
  return row
end
