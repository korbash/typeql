local fields = tq.namespace("vertical_email_fields")
local storage = tq.file_namespace("storage")
tq.use(fields)
tq.set_default_namespace(fields)
fields.Person = tq.dimension()
local person = fields.Person:with_namespace(fields)
person:declare("id", tq.Integer, {inverse=true})
person:declare("email", tq.String | nil)
local people = fields.Person:materialized_as{database="fixture",table="LAYOUT_PERSON",key={"ID"}}
people.ID = person.id
local has_email = fields.Person:filter(person.email:is_not(nil))
local email = has_email:materialized_as{database="fixture",table="LAYOUT_EMAIL",key={"ID"}}
email.ID = person.id
email.EMAIL = person.email
storage.People = people
storage.Email = email
person:require_storage{from = {storage.People, storage.Email}}
local result = fields.Person:with_namespace(tq.file_namespace("output"))
result.id = person.id
result.email = person.email
return result
