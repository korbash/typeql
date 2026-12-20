
local core=tq.namespace('core')
tq.set_default_namespace(core)
tq.use(core)
core.User=tq.dimension{key = tq.Number}
core.Bot=tq.dimension(core.User)
core.Deal=tq.dimension{key = tq.Number}
local User,Bot,Deal=core.User,core.Bot,core.Deal
User.identifier = User.id.key[1]
User:declare('name',tq.String)
User:declare('email',tq.String|nil)
User:declare('registration_date',tq.Date|nil)
User:declare('kind',tq.String)
User:declare('confirmed',tq.Bool|nil)
User.display_name=User.name
local bots=tq.namespace('bots')
Bot:with_namespace(bots).name='Automated agent'
Bot:with_namespace(bots).upper_name=User:with_namespace(core).name:upper()
Deal.identifier = Deal.id.key[1]
Deal:declare('buyer',User|nil)
Deal:declare('amount',tq.Number)
return core
