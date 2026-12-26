local people = tq.namespace("people")
local dwh = tq.namespace("dwh")
people.User = tq.dimension{key = tq.String}
local User = people.User:with_namespace(people)
User:declare("name", tq.String)
local t = tq.catalog{schema = people.User, rows = {
  {ID = "ann", NAME = "Ann"},
  {ID = "bob", NAME = "Bob"}}}
t.ID = User.id.key[1]
t.NAME = User.name
dwh.USERS = t
