local fields = tq.namespace("window_population_fields")
tq.use(fields)
tq.set_default_namespace(fields)
local base = tq.use("probe_support").build(fields, tq.file_namespace("storage"))

tq.namespace("window_population_probes").build = function(kind)
  local Reading, r = base("Reading", tq.Integer, {date_text = tq.String, number_text = tq.String}, {
    {ID = 1, DATE_TEXT = "2024-01-02", NUMBER_TEXT = "10"},
    {ID = 2, DATE_TEXT = "bad", NUMBER_TEXT = "bad"},
    {ID = 3, DATE_TEXT = "2026-03-04", NUMBER_TEXT = "30"},
  })
  local ns = tq.file_namespace("output")
  local date_ok = r.date_text:is(tq.String(tq.Date))
  if kind == "own_filter" then
    fields.Valid = Reading:filter(date_ok)
    local valid = fields.Valid:with_namespace(fields)
    local out = fields.Valid:with_namespace(ns)
    out.identifier = valid.id.key[1]
    out.previous = valid.date_text:to_date():to_year():lag{order_by = valid.id.key[1]}
    return out
  end
  if kind == "external_filter" then
    local previous = r.date_text:to_date():to_year():lag{order_by = r.id.key[1]}
    fields.Outer = Reading:filter(date_ok)
    local out = fields.Outer:with_namespace(ns)
    out.identifier = r.id.key[1]
    out.previous = previous
    return out
  end
  local out = Reading:with_namespace(ns)
  out.identifier = r.id.key[1]
  if kind == "aggregate" then
    local maximum = r.date_text:to_date():to_year():max():at(tq.unit)
    out.previous = Reading:case{{date_ok, maximum}}
  elseif kind == "try_parse" then
    local number_ok = r.number_text:is(tq.String(tq.Number))
    out.previous = Reading:case{{number_ok, r.number_text:to_number():lag{order_by = r.id.key[1]}}}
  else
    out.previous = Reading:case{{date_ok, r.date_text:to_date():to_year():lag{order_by = r.id.key[1]}}}
  end
  return out
end
