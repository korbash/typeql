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
  out.identifier = source.id.key[1]
  local value = a.id.key[1]:inverse(source.id.key[1])
  local two = source.id.key[1]:literal(2, tq.Integer)
  local other
  if family == "reference" then
    other = a.id.key[1]:inverse(two)
  else
    other = b.id.key[1]:inverse(two)
  end
  for index = 1, count do
    value = source.id.key[1]:gt(index):choose(value, source.id.key[1]:lt(-index):choose(value, other))
  end
  if family == "reference" then
    out.value = value:with_namespace(fields).name
  else
    out.value = value:is(A | B)
  end
  return out
end

tq.namespace("typed_layout_probes").binding = function(key)
  fields.Person = tq.dimension{key = tq.Integer}
  local person = fields.Person:with_namespace(fields)
  local codes = fields.Person:with_namespace(identities)
  person.identifier = person.id.key[1]
  codes:declare("code", tq.String, {inverse=true})
  local people = fields.Person:materialized_as{database="fixture",table="LAYOUT_PERSON",key={key}}
  people.ID = person.id.key[1]
  people.CODE = codes.code
  storage.People = people
  if key == "ID" then
    person:require_storage{from = {storage.People}}
  else
    codes:require_storage{from = {storage.People}}
  end

  fields.Sale = tq.dimension{key = tq.Integer}
  local sale = fields.Sale:with_namespace(fields)
  sale.identifier = sale.id.key[1]
  sale:declare("buyer", fields.Person)
  local sales = fields.Sale:materialized_as{database="fixture",table="LAYOUT_SALE",key={"ID"}}
  sales.ID = sale.id.key[1]
  if key == "ID" then
    sales.BUYER_ID = sale.buyer:with_namespace(fields).id.key[1]
  else
    sales.BUYER_CODE = sale.buyer:with_namespace(identities).code
  end
  storage.Sales = sales
  sale:require_storage{from = {storage.Sales}}

  local result = fields.Sale:with_namespace(tq.file_namespace("output"))
  result.identifier = sale.id.key[1]
  if key == "ID" then
    result.buyer = sale.buyer.id.key[1]
  else
    result.buyer = sale.buyer:with_namespace(identities).code
  end
  return result
end
