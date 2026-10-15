local tq = require('typeql')
local project = tq.project { name = 'dimensions_demo' }

local Human = project:dimension('Human', tq.Number)
local Bot = project:dimension('Bot', tq.Number)
local User = project:dimension(Human | Bot, 'User')
local Deal = project:dimension('Deal', tq.Number)

local user_id = project:metric(User, 'id', tq.Number, { inverse = true })
local user_name = project:metric(User, 'name', tq.String)
local email = project:metric(User, 'email', tq.String | tq.Null)
local registered = project:metric(User, 'registration_date', tq.Date | tq.Null)
local kind = project:metric(User, 'kind', tq.String)
local confirmed = project:metric(User, 'confirmed', tq.Bool | tq.Null)
local bot_id = project:metric(Bot, 'id', tq.Number, { inverse = true })
local bot_name = project:metric(Bot, 'name', tq.String)
local upper_name = project:metric(User, 'upper_name', tq.String, function(user)
  return user.name:upper()
end)
local deal_id = project:metric(Deal, 'id', tq.Number, { inverse = true })
local buyer = project:metric(Deal, 'buyer', User | tq.Null)
local amount = project:metric(Deal, 'amount', tq.Number)

-- Importing this module brings all its top-level declarations into scope,
-- including metrics that are not individually listed in this return table.
return { project = project, Human = Human, Bot = Bot, User = User, Deal = Deal,
  bot_id = bot_id, bot_name = bot_name, user_id = user_id }
