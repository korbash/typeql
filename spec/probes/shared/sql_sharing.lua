local support = tq.use("probe_support")
local fields = tq.namespace("sql_sharing_fields")
local storage = tq.file_namespace("storage")
tq.use(fields)
tq.set_default_namespace(fields)
local base = support.build(fields, storage)

local function fixture()
  local P, p = base("Input", tq.Integer, {
    x = tq.Integer | nil, z = tq.Integer | nil, flag = tq.Bool | nil,
    total = tq.Bool, date = tq.String,
  }, {
    {ID = 1, X = 2, Z = 0, FLAG = true, TOTAL = true, DATE = "2026-01-02"},
    {ID = 2, X = 5, Z = 2, FLAG = false, TOTAL = false, DATE = "invalid"},
    {ID = 3, Z = 2, TOTAL = true, DATE = "2026-13-01"},
    {ID = 4, X = 7, FLAG = true, TOTAL = false, DATE = "2026-01-02"},
  })
  local A, a = base("A", tq.Integer, {name = tq.String}, {
    {ID = 1, NAME = "a1"}, {ID = 2, NAME = "a2"},
  })
  local _, b = base("B", tq.Integer, {name = tq.String}, {{ID = 2, NAME = "b2"}})
  local _, calendar = base("Calendar", tq.Day, {name = tq.String}, {
    {ID = tq.value(tq.Day, "2026-01-02"), NAME = "jan2"},
  })
  return P, p, A, a, b, calendar
end

local function scope(value)
  return value:with_namespace(fields)
end

tq.namespace("probe_sql_sharing").build = function(family, n)
  local P, p, A, a, b, calendar = fixture()
  local out = P:with_namespace(tq.file_namespace("output"))
  out.identifier = p.id.key[1]
  local intermediates = P:with_namespace(tq.file_namespace("intermediate"))
  local function step(index, value)
    local name = "step_" .. index
    intermediates[name] = value
    return intermediates[name]
  end

  if family == "nullable" or family == "total" then
    local v = p.x
    local condition = family == "nullable" and p.flag or p.total
    for k = 1, n do v = step(k, condition:choose(v + 1, v)) end
    out.value = v
  elseif family == "reference" or family == "membership" then
    local f = a.id.key[1]:inverse(p.id.key[1])
    local key = p.id.key[1]:literal(2, tq.Integer)
    local other = family == "reference" and a.id.key[1]:inverse(key) or b.id.key[1]:inverse(key)
    for k = 1, n do
      f = step(k, p.id.key[1]:gt(k):choose(f, p.id.key[1]:lt(-k):choose(f, other)))
    end
    out.value = family == "reference" and scope(f).name or f:is(A)
  elseif family == "tuple" then
    local t = tq.tuple{l = p.x, r = p.z}
    for k = 1, n do
      t = step(k, p.id.key[1]:gt(k):choose(tq.tuple{l = t.l, r = t.r}, t))
    end
    out.value = t.l
  elseif family == "coalesce" then
    local y = p.x:to_number()
    for k = 1, n do y = step(k, y:coalesce(y / p.z)) end
    out.value = y
  elseif family == "stages" then
    local v = p.id.key[1]
    for k = 1, n do v = step(k, p.id.key[1]:gt(k):choose(v + 1, v)) end
    local test = v:gt(p.x)
    local bucket = test:choose(1, 2)
    out.aggregate = bucket:sum{by = p.id.key[1]}:at(p.id.key[1]) + test:choose(3, 4)
    out.window = bucket:lag{partition_by = test, order_by = p.id.key[1]}
    out.lookup = scope(a.id.key[1]:inverse(bucket)).name
  elseif family == "subquery" then
    local v = p.x:sum{by = p.id.key[1]}:at(p.id.key[1])
    for k = 1, n do
      v = step(k, P:case{{p.id.key[1]:gt(k), v + 1}, {p.id.key[1]:lt(-k), v + 2}, default = v})
    end
    out.value = v
  elseif family == "division" then
    local value = p.x / p.z
    out.first = p.flag:choose(value + 1, 20)
    out.second = P:case{{p.flag, value + 2}, default = 30}
  elseif family == "date" then
    local value = p.date:to_date()
    out.first = p.flag:choose(P:case{{p.id.key[1]:eq(1), value}}, nil)
    out.second = P:case{{p.id.key[1]:eq(4), value:to_month()}, default = tq.value(tq.Day, "2000-01-01")}
  elseif family == "crossed_guards" then
    local C, c = base("Crossed", tq.Integer, {first = tq.String, second = tq.String}, {
      {ID = 1, FIRST = "2026-01-03", SECOND = "invalid"},
      {ID = 2, FIRST = "2026-01-02", SECOND = "2026-01-02"},
      {ID = 3, FIRST = "invalid", SECOND = "2026-01-03"},
      {ID = 4, FIRST = "2026-01-02", SECOND = "2026-01-02"},
    })
    local matching = tq.value(tq.Day, "2026-01-02")
    local first = c.first:to_date():eq(matching)
    local second = c.second:to_date():eq(matching)
    local result = C:with_namespace(tq.file_namespace("output"))
    result.identifier = c.id.key[1]
    result.first = C:case{{c.id.key[1]:lt(3), C:case{{first, second}}}}
    result.second = C:case{{c.id.key[1]:gt(2), C:case{{second, first}}}}
    return result
  elseif family == "lookup" then
    local value = scope(calendar.id.key[1]:inverse(p.date:to_date())).name
    out.first = p.flag:choose(P:case{{p.id.key[1]:eq(1), value:upper()}}, "false")
    out.second = P:case{{p.id.key[1]:eq(4), value:lower()}, default = "empty"}
  else
    error("Unknown SQL sharing probe " .. family)
  end
  return out
end
