local tq = require('typeql')
local core = tq.namespace('core')
tq.set_default_namespace(core)
tq.use(core)
core.User = tq.dimension(tq.Number)
core.Bot = tq.dimension(tq.Number, { parent = core.User })
local User, Bot = core.User, core.Bot
User:declare('id', tq.Number, { inverse = true })
User:declare('name', tq.String)
User.display_name = User.name
User:declare('email', tq.String | nil)
Bot.with_namespace(tq.namespace('bots')):declare('name', tq.String)
return { User = User, Bot = Bot }
