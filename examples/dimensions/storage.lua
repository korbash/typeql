-- step 5: retained physical/SQL fixture uses removed project/named-local/application syntax;
-- port its complete binding/query behavior through namespaces before re-enabling it.
local schema = require('examples.dimensions.schema')
local project, User, Bot, Deal = schema.project, schema.User, schema.Bot, schema.Deal

local Users = project:table('Users', {
  user_id = User.id,
  name = User.name,
  email = User.email,
  registered = User.registration_date,
  kind = User.kind,
  confirmed = User.confirmed,
})
local Deals = project:table('Deals', {
  deal_id = Deal.id,
  buyer_id = Deal.buyer.id,
  amount = Deal.amount,
})

User:from(Users)
Deal:from(Deals)
Bot:from(Users, function(stored)
  local bots = stored:filter(stored.kind:eq('bot'))
  return {
    [schema.bot_id] = bots.user_id,
    [schema.bot_name] = bots.name:literal('Automated agent'),
  }
end)
return { Users = Users, Deals = Deals }
