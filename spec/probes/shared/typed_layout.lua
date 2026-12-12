local support = tq.use("probe_support")
local fields = tq.namespace("typed_layout_fields")
local storage = tq.file_namespace("storage")
local identities = tq.namespace("typed_layout_keys")
tq.use(fields)
tq.set_default_namespace(fields)
local base = support.build(fields, storage)

tq.namespace("typed_layout_probes").nested = function(family, count)
  local Source, source = base("Source", tq.Integer, {}, {{ID=1}, {ID=2}, {ID=3}, {ID=4}})
  local A, a = base("A", tq.Integer, {name=tq.String}, {{ID=1, NAME="a1"}, {ID=2, NAME="a2"}})
  local B, b = base("B", tq.Integer, {name=tq.String}, {{ID=2, NAME="b2"}})
  local out = Source:with_namespace(tq.file_namespace("output"))
  out.id = source.id
  local value = a.id:inverse(source.id)
  local two = source.id:literal(2, tq.Integer)
  local other
  if family == "reference" then
    other = a.id:inverse(two)
  else
    other = b.id:inverse(two)
  end
  for index = 1, count do
    value = source.id:gt(index):choose(value, source.id:lt(-index):choose(value, other))
  end
  if family == "reference" then
    out.value = value:with_namespace(fields).name
  else
    out.value = value:is(A | B)
  end
  return out
end

tq.namespace("typed_layout_probes").binding = function(key)
  fields.Person = tq.dimension()
  local person = fields.Person:with_namespace(fields)
  local codes = fields.Person:with_namespace(identities)
  person:declare("id", tq.Integer, {inverse=true})
  codes:declare("code", tq.String, {inverse=true})
  local people = fields.Person:materialized_as{database="fixture",table="LAYOUT_PERSON",key={key}}
  people.ID = person.id
  people.CODE = codes.code
  storage.People = people
  if key == "ID" then
    person:require_storage{from = {storage.People}}
  else
    codes:require_storage{from = {storage.People}}
    fields.Person._value = codes.code
  end

  fields.Sale = tq.dimension()
  local sale = fields.Sale:with_namespace(fields)
  sale:declare("id", tq.Integer, {inverse=true})
  sale:declare("buyer", fields.Person)
  local sales = fields.Sale:materialized_as{database="fixture",table="LAYOUT_SALE",key={"ID"}}
  sales.ID = sale.id
  if key == "ID" then
    sales.BUYER_ID = sale.buyer:with_namespace(fields).id
  else
    sales.BUYER_CODE = sale.buyer:with_namespace(identities).code
  end
  storage.Sales = sales
  sale:require_storage{from = {storage.Sales}}

  local result = fields.Sale:with_namespace(tq.file_namespace("output"))
  result.id = sale.id
  result.buyer = sale.buyer
  return result
end
