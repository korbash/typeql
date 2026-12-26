local support = tq.use("probe_support")
local fields = tq.namespace("row_identity_fields")
local output = tq.file_namespace("output")
local storage = tq.file_namespace("storage")
tq.use(fields)
tq.set_default_namespace(fields)
local base = support.build(fields, storage)

local function facts()
  return base("Fact", tq.Integer, {
    g = tq.Integer | nil, x = tq.Integer, buyer_key = tq.Integer, seller_key = tq.Integer,
  }, {
    {ID = 1, G = 1, X = 2, BUYER_KEY = 1, SELLER_KEY = 2},
    {ID = 2, G = 1, X = 3, BUYER_KEY = 2, SELLER_KEY = 1},
    {ID = 3, G = 2, X = 7, BUYER_KEY = 1, SELLER_KEY = 1},
    {ID = 4, G = 2, X = 11, BUYER_KEY = 2, SELLER_KEY = 2},
  })
end

local function people()
  return base("Person", tq.Integer, {name = tq.String, credit = tq.Integer}, {
    {ID = 1, NAME = "Ada", CREDIT = 20},
    {ID = 2, NAME = "Ben", CREDIT = 50},
  })
end

local function along(family, n)
  local Fact, f = facts()
  local out = Fact:with_namespace(output)
  out.identifier = f.id.key[1]
  local v = f.x
  local key = f.g
  if family == "computed_key" then key = f.g + 1 end
  for _ = 1, n do
    if family == "group" or family == "computed_key" then
      v = v - v:sum{by = key}:at(key)
    elseif family == "unkeyed" then
      v = v - v:sum():at(tq.unit)
    else
      v = v + v:lag{partition_by = f.g, order_by = f.id.key[1]}:coalesce(0)
    end
  end
  out.value = v
  return out
end

local function population(kind)
  local Fact, f = facts()
  local out = Fact:with_namespace(output)
  out.identifier = f.id.key[1]
  local key = f.g
  if kind == "guarded_key" then
    key = f.id.key[1]:lt(4):choose(f.g, nil)
  end
  if kind == "filtered_population" then
    fields.Selected = Fact:filter(f.id.key[1]:lt(4))
    local Selected = fields.Selected
    local s = Selected:with_namespace(fields)
    local filtered = Selected:with_namespace(output)
    filtered.total = s.x:sum{by = s.g}:at(s.g)
    return filtered
  end
  out.total = f.x:sum{by = key}:at(key)
  if kind == "two_measures" then
    out.low = f.x:min{by = key}:at(key)
  elseif kind == "window" then
    out.prior = f.x:lag{partition_by = key, order_by = f.id.key[1]}
  elseif kind == "window_after_group" then
    out.prior = f.x:sum{by = key}:at(key):lag{partition_by = key, order_by = f.id.key[1]}
  end
  return out
end

local function access(kind)
  local Person, p = people()
  if kind == "self_product" or kind == "filtered_product" then
    local Side = Person
    if kind == "filtered_product" then Side = Person:filter(p.credit:gt(20)) end
    fields.Pair = tq.product{buyer = Person, seller = Side}
    local Pair = fields.Pair
    local out = Pair:with_namespace(output)
    out.buyer_id = Pair.buyer:with_namespace(fields).id.key[1]
    out.seller_id = Pair.seller:with_namespace(fields).id.key[1]
    return out
  end
  local Fact, f = facts()
  local buyer = p.id.key[1]:inverse(f.buyer_key):with_namespace(fields)
  local seller = p.id.key[1]:inverse(f.seller_key):with_namespace(fields)
  local out = Fact:with_namespace(output)
  out.identifier = f.id.key[1]
  out.name = buyer.name
  if kind == "same_path" or kind == "many_properties" then
    out.credit = buyer.credit
  end
  if kind == "many_properties" then
    out.double_credit = buyer.credit * 2
    out.has_name = buyer.name:is_not(nil)
  elseif kind == "two_paths" then
    out.seller = seller.name
  end
  return out
end

local function narrowing(kind, n)
  local Fact, f = facts()
  local other, o = base("Other", tq.Integer, {x = tq.Integer}, {{ID = 5, X = 17}})
  fields.Result = tq.one_of{Fact, other}
  local Result = fields.Result
  local output_rows = Result:with_namespace(output)
  output_rows.identifier = Result:case{{Result:is(Fact), f.id.key[1]}, default = o.id.key[1]}
  local stable = f.x:literal(10, tq.Integer) + f.x:literal(3, tq.Integer)
  local x = f.x
  if kind == "test_projection" then x = f.g:coalesce(0) end
  local inner = Fact:case{{f.id.key[1]:lt(3), x + stable}, default = x - stable}
  if kind == "two_cases" then
    inner = Fact:case{{f.id.key[1]:eq(2), inner + stable}, default = inner}
  elseif kind == "unrelated_filter" then
    inner = Fact:case{{f.buyer_key:eq(1), inner}, default = inner + 0}
  elseif kind == "reverse_case" then
    inner = Fact:case{{f.id.key[1]:gt(2), x - stable}, default = x + stable}
  elseif kind == "growth" then
    inner = x
    for level = 1, n do
      inner = Fact:case{{f.id.key[1]:gt(level), inner + stable}, default = inner}
    end
  end
  output_rows.value = Result:case{{Result:is(Fact), inner}, default = o.x + 13}
  return output_rows
end

tq.namespace("row_identity_probes").along = along
tq.namespace("row_identity_probes").population = population
tq.namespace("row_identity_probes").access = access
tq.namespace("row_identity_probes").narrowing = narrowing
