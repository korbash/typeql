local fields = tq.namespace("overlap_image_fields")
local storage = tq.file_namespace("storage")
tq.use(fields)
tq.set_default_namespace(fields)
local base = tq.use("probe_support").build(fields, storage)
local Person, person = base("Person", tq.Integer, {name=tq.String}, {
  {ID=1, NAME="Ana"}, {ID=2, NAME="Boris"}, {ID=3, NAME="Ira"},
})
local _, deal = base("Deal", tq.Integer, {buyer=tq.Integer, seller=tq.Integer}, {
  {ID=1, BUYER=1, SELLER=2}, {ID=2, BUYER=2, SELLER=3},
})
local buyers = person.id.key[1]:inverse(deal.buyer):image()
local sellers = person.id.key[1]:inverse(deal.seller):image()
fields.People = buyers | sellers
local result = fields.People:with_namespace(tq.file_namespace("output"))
result.name = person.name
return result
