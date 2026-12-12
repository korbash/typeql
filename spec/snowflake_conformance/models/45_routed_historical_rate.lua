
local schema, tables = tq.namespace("route"), tq.namespace("route_tables")
tq.use(schema)
tq.set_default_namespace(schema)
local routes = {"a", "d", "i", "j"}
local kind
for _, route in ipairs(routes) do
  local literal = tq.value(tq.String, route)
  kind = kind and (kind | literal) or literal
end

schema.Event = tq.dimension()
local event = schema.Event:with_namespace(schema)
event:declare("id", tq.product{route = kind, native = tq.Integer}, {inverse = true})
event:declare("day", tq.Integer)
event:declare("at", tq.Time)

local catalog = true
local day = {a = 0, d = 2, i = 2, j = 2}
local raw = {
  a = {ID = 1, AMOUNT = 90, CURRENCY = "RUB", OPPOSITE = 0, CODE = "USD"},
  d = {ID = 2, AMOUNT = 30, CURRENCY = "RUB", OPPOSITE = 0, CODE = "USD"},
  i = {ID = 3, AMOUNT = 99, CURRENCY = "RUB", OPPOSITE = 9, CODE = "USD"},
  j = {ID = 4, AMOUNT = 99, CURRENCY = "USD", OPPOSITE = 6, CODE = "RUB"},
}
local function table_for(set, name, rows)
  if catalog then
    return tq.catalog{schema = set, rows = rows}
  end
  return set:materialized_as{database = "fixture", table = name, key = {"ID"}}
end

local sources, amounts, currencies, opposites, codes = {}, {}, {}, {}, {}
for index, route in ipairs(routes) do
  local suffix = route:upper()
  local branch = event.id.route:eq(route)
  local population = schema.Event:filter(branch)
  local at = route == "a" and "2024-03-31T23:00:00Z" or "2024-04-01T00:00:00Z"
  local source = table_for(population, "EVENT_" .. suffix, {{ID = index, DAY = day[route], AT = at}})
  source.ID, source.DAY, source.AT = event.id.native, event.day, event.at
  tables["EVENT_" .. suffix] = source
  sources[#sources + 1] = tables["EVENT_" .. suffix]

  schema["Detail_" .. route] = tq.dimension()
  local set = schema["Detail_" .. route]
  local detail = set:with_namespace(schema)
  detail:declare("id", tq.Integer, {inverse = true})
  detail:declare("amount", tq.Number)
  detail:declare("currency", tq.String)
  detail:declare("opposite", tq.Number)
  detail:declare("code", tq.String)
  local table = table_for(set, "DETAIL_" .. suffix, {raw[route]})
  table.ID, table.AMOUNT = detail.id, detail.amount
  table.CURRENCY, table.OPPOSITE, table.CODE = detail.currency, detail.opposite, detail.code
  tables["DETAIL_" .. suffix] = table
  detail:require_storage{from = {tables["DETAIL_" .. suffix]}}
  local value = detail.id:inverse(event.id.native):with_namespace(schema)
  amounts[#amounts + 1] = {branch, value.amount}
  currencies[#currencies + 1] = {branch, value.currency}
  opposites[#opposites + 1] = {branch, value.opposite}
  codes[#codes + 1] = {branch, value.code}
end
event:require_storage{from = sources}
event.amount = event:case(amounts)
event.currency = event:case(currencies)
event.opposite = event:case(opposites)
event.code = event:case(codes)

schema.Rate = tq.dimension()
local rate = schema.Rate:with_namespace(schema)
rate:declare("id", tq.Integer, {inverse = true})
rate:declare("value", tq.Number)
local rates = table_for(schema.Rate, "RATE", {{ID = 1, VALUE = 0.5}, {ID = 4, VALUE = 0.25}})
rates.ID, rates.VALUE = rate.id, rate.value
tables.RATE = rates
rate:require_storage{from = {tables.RATE}}
local observed_day = rate.id:max{by = rate.id}:asof(event.day, {fallback = "next"})
local historical = rate.id:inverse(observed_day):with_namespace(schema).value

local other_side = event.id.route:eq("i"):or_(event.id.route:eq("j"))
local amount = event:case{{other_side, event.opposite}, default = event.amount}
local currency = event:case{{other_side, event.code}, default = event.currency}
local usd = event:case{{currency:eq("RUB"), amount * historical}, {currency:eq("USD"), amount}}
local output = tq.file_namespace("output")
local cutoff = tq.value(tq.Time, "2024-04-01T00:00:00Z")
output.Rows = schema.Event:filter(event.at:gte(cutoff))
local rows = output.Rows:with_namespace(output)
rows.route = event.id.route
rows.value = usd
return rows
