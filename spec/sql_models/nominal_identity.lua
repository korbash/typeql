local tq = require('typeql')
local fixture = require('support')
local schema = tq.namespace('sql.nominal_identity.schema')
tq.use(schema, {only={'bot_type','comment'}})
tq.use('sql.nominal_identity.grouped', {only={'total'}})
local query = fixture.queries('nominal_identity')
local group_keys=tq.file_namespace('group_keys')
tq.set_default_namespace(group_keys)

local function catalog(name, id_type, properties, rows)
  return fixture.catalog(schema, 'sql.nominal_identity', name, id_type, properties, rows)
end

local User, user = catalog('User', tq.String, {}, {{id='shared'}})
local Bot, bot = catalog('Bot', tq.String, {bot_type=tq.String, comment=tq.String}, {
  {id='shared',bot_type='interactive',comment='Requests'},
})
local Actor = tq.one_of{User,Bot}
local actor = Actor:with_namespace(schema)
local actor_id = Actor:case{{User,user.id},{Bot,bot.id}}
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

local total = Deal:count{by={actor=reference}}
local grouped = total:defined()
local keys = grouped:with_namespace(group_keys)
local key = keys.actor
query('grouped', grouped, {id=key,total=total,kind=key.bot_type})
query('group_lookup', Deal, {id=deal.id,total=reference.total})

schema.UserAlias = User
local AliasDeal, alias_deal = catalog('AliasDeal', tq.Integer, {actor_id=tq.String, aliased=tq.Bool}, {
  {id=1,actor_id='shared',aliased=false}, {id=2,actor_id='shared',aliased=true},
})
local alias_user = schema.UserAlias:with_namespace(schema)
local alias_reference = alias_deal.aliased:choose(
  alias_user.id:inverse(alias_deal.actor_id), user.id:inverse(alias_deal.actor_id)
)
local alias_count = AliasDeal:count{by={id=alias_reference}}
local alias_groups = alias_count:defined()
local alias_keys = alias_groups:with_namespace(group_keys)
query('alias_group', alias_groups, {id=alias_keys.id,total=alias_count})

local by = {buyer=reference:cube(),seller=reference:cube()}
local cube_view = tq.file_namespace('actor_cube')
local cube = tq.cube{namespace=cube_view,by=by,metrics={total=Deal:count{by=by}}}
local axes = cube:with_namespace(cube_view)
query('actor_cube', cube, {
  buyer=axes.buyer, seller=axes.seller, level=axes.level, total=axes.total,
  buyer_kind=axes.buyer.bot_type, seller_kind=axes.seller.bot_type,
})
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
