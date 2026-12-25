-- A file returns a dimension. Each query is an exact population with its own
-- ordinary namespace of output metrics; no report/model object is constructed.

local schema=tq.namespace('core')

tq.use('core');tq.use('bots',{prefix='bot_'})
local core,bots=tq.namespace('core'),tq.namespace('bots')
local User,Bot,Deal=schema.User,schema.Bot,schema.Deal
local user,deal=User:with_namespace(core),Deal:with_namespace(core)
local exports=tq.namespace('dimension_queries')
exports.profiles=User
local profiles=User:with_namespace(tq.namespace('dimension_query.profiles'))
profiles.identifier=user.id.key[1];profiles.email=user.email;profiles.registered=user.registration_date
local WithConfirmation=user.confirmed:defined()
exports.confirmed=WithConfirmation
local confirmed=exports.confirmed:with_namespace(tq.namespace('dimension_query.confirmed'))
confirmed.identifier=user.id.key[1];confirmed.confirmed=user.confirmed
local sales_namespace=tq.namespace('dimension_query.sales')
tq.set_default_namespace(sales_namespace)
local email=deal.buyer.email:lower()
local Sales=email:image{'email'}
Sales.revenue=deal.amount:sum{by=email}
Sales.deals=Deal:count{by=email}
exports:with_fields_in(sales_namespace).sales=Sales
exports.bots=Bot
local bot_rows=Bot:with_namespace(tq.namespace('dimension_query.bots'))
bot_rows.name=Bot:with_namespace(bots).name
exports.inverse=Deal
local related=Deal:with_namespace(tq.namespace('dimension_query.inverse'))
related.deal=deal.id.key[1];related.email=deal.buyer.email
exports.membership=User
local membership=User:with_namespace(tq.namespace('dimension_query.membership'))
membership.identifier=user.id.key[1];membership.present=User:is(WithConfirmation);membership.email_is_null=user.email:is()
local OnlyBots=User:filter(User:is(Bot))
exports.narrowed=OnlyBots
local narrowed=exports.narrowed:with_namespace(tq.namespace('dimension_query.narrowed'))
narrowed.identifier=user.id.key[1];narrowed.name=Bot:with_namespace(bots).name;narrowed.upper_name=Bot:with_namespace(bots).upper_name
return profiles
