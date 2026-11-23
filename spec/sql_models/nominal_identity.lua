local tq = require('typeql')
local fixture = require('support')
local schema = tq.namespace('sql.nominal_identity.schema')
tq.use(schema, {only={'bot_type','comment'}})
tq.use('sql.nominal_identity.grouped', {only={'total'}})
local query = fixture.queries('nominal_identity')

local function catalog(name, id_type, properties, rows)
  return fixture.catalog(schema, 'sql.nominal_identity', name, id_type, properties, rows)
end

local User, user = catalog('User', tq.String, {}, {{id='shared'}})
local Bot, bot = catalog('Bot', tq.String, {bot_type=tq.String, comment=tq.String}, {
  {id='shared',bot_type='interactive',comment='Requests'},
})
local Actor = tq.one_of{User,Bot}
local actor = Actor:with_namespace(schema)
local actor_id = Actor:case{{Actor:is(User),user.id},{Actor:is(Bot),bot.id}}
query('actors', Actor, {kind=actor.bot_type})
query('actor_values', Actor, {id=actor_id, kind=actor.bot_type})
query('projected', actor.bot_type:defined(), {id=actor_id, kind=actor.bot_type})

local Deal, deal = catalog('Deal', tq.Integer, {actor_id=tq.String | nil, variant=tq.String}, {
  {id=6,actor_id='shared',variant='user'},
  {id=7,actor_id='shared',variant='bot'},
  {id=8,variant='bot'},
})
local reference = Deal:case{
  {deal.variant:eq('user'), user.id:inverse(deal.actor_id)},
  {deal.variant:eq('bot'), bot.id:inverse(deal.actor_id)},
}
query('references', Deal, {
  id=deal.id, actor=reference, kind=reference.bot_type, comment=reference.comment,
  is_bot=reference:is(Bot), has_actor=reference:is_not(),
})

local total = Deal:count{by=reference}
local grouped = reference:image{'actor'}
local key = grouped.actor
query('grouped', grouped, {id=key,total=total,kind=key.bot_type}, true)
query('group_lookup', Deal, {id=deal.id,total=reference.total})

schema.UserAlias = User
local AliasDeal, alias_deal = catalog('AliasDeal', tq.Integer, {actor_id=tq.String, aliased=tq.Bool}, {
  {id=1,actor_id='shared',aliased=false}, {id=2,actor_id='shared',aliased=true},
})
local alias_user = schema.UserAlias:with_namespace(schema)
local alias_reference = alias_deal.aliased:choose(
  alias_user.id:inverse(alias_deal.actor_id), user.id:inverse(alias_deal.actor_id)
)
local alias_count = AliasDeal:count{by=alias_reference}
local alias_groups = alias_reference:image{'id'}
query('alias_group', alias_groups, {id=alias_groups.id,total=alias_count}, true)

local report = require('spec.grouped_report')
local function roles(input)
  local actor = input:case{
    {input.variant:eq('user'), user.id:inverse(input.actor_id)},
    {input.variant:eq('bot'), bot.id:inverse(input.actor_id)},
  }
  return {buyer=actor, seller=actor}
end
local cube = report(Deal, schema, roles, {'buyer','seller'},
  {{},{'buyer'},{'seller'},{'buyer','seller'}},
  {total=function(input,key) return input:count{by=key} end})
query('actor_cube', cube, {
  buyer=cube.buyer, seller=cube.seller, level=cube.level, total=cube.total,
  buyer_kind=cube.buyer.bot_type, seller_kind=cube.seller.bot_type,
}, true)
local ranked = reference:top{by=deal.id,limit=1}
query('ranked_actors', Deal, {id=deal.id,actor=ranked,kind=ranked.bot_type})
local position = deal.id:row_number{partition_by=reference,order_by=deal.id}
query('actor_positions', Deal, {id=deal.id,position=position})

local Visit, visit = catalog('Visit', tq.Integer, {actor_id=tq.String | nil, variant=tq.String}, {
  {id=1,actor_id='shared',variant='user'},
  {id=2,actor_id='shared',variant='bot'},
  {id=3,actor_id='shared',variant='user'},
  {id=4,variant='user'},
  {id=5,variant='bot'},
})
local user_ref = user.id:inverse(visit.actor_id)
local bot_ref = bot.id:inverse(visit.actor_id)
local visitor = Visit:case{
  {visit.variant:eq('user'), user_ref},
  {visit.variant:eq('bot'), bot_ref},
}
local previous = visitor:lag{order_by=visit.id}
query('compare_references', Visit, {
  id=visit.id, same=user_ref:eq(bot_ref), different=user_ref:ne(bot_ref),
  is_user=visitor:eq(user_ref),
})
query('lag_references', Visit, {
  id=visit.id, previous=previous, previous_is_bot=previous:is(Bot),
})
query('uniq_references', tq.Unit, {value=visitor:uniq()})

local visitors = visitor:image{'actor'}
query('visitor_counts', visitors, {
  id=visitors.actor, kind=visitors.actor.bot_type, visits=Visit:count{by=visitor},
}, true)
