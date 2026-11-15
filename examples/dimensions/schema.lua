local tq = require('typeql')
local core = tq.namespace('core')
tq.use(core)

core.User = tq.dimension(tq.Number)
core.Bot = tq.dimension(tq.Number, { parent = core.User })
local User, Bot = core.User, core.Bot
core.id = tq.metric(User, tq.Number, { inverse = true })
core.name = tq.metric(User, tq.String)
core.name = core.name -- Re-exporting the same object preserves identity.
core.email = tq.metric(User, tq.String | tq.Null)
local bots = tq.namespace('bots')
bots.name = tq.metric(Bot, tq.String)
return { User = User, Bot = Bot }
