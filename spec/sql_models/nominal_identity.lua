
local fixture = tq.use('sql_fixtures')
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
local actor_id = Actor:case{{Actor:is(User),user.id.key[1]},{Actor:is(Bot),bot.id.key[1]}}
query('actors', Actor, {kind=actor.bot_type})
query('actor_values', Actor, {identifier=actor_id, kind=actor.bot_type})
query('projected', actor.bot_type:defined(), {identifier=actor_id, kind=actor.bot_type})

local Deal, deal = catalog('Deal', tq.Integer, {actor_id=tq.String | nil, variant=tq.String}, {
  {id=6,actor_id='shared',variant='user'},
  {id=7,actor_id='shared',variant='bot'},
  {id=8,variant='bot'},
})
local reference = Deal:case{
  {deal.variant:eq('user'), user.id.key[1]:inverse(deal.actor_id)},
  {deal.variant:eq('bot'), bot.id.key[1]:inverse(deal.actor_id)},
}
query('references', Deal, {
  identifier=deal.id.key[1], actor=reference, kind=reference.bot_type, comment=reference.comment,
  is_bot=reference:is(Bot), has_actor=reference:is_not(),
})

local total = Deal:count{by=reference}
local grouped = reference:image{'actor'}
local key = grouped.actor
query('grouped', grouped, {identifier=key,total=total,kind=key.bot_type}, true)
query('group_lookup', Deal, {identifier=deal.id.key[1],total=reference.total})

schema.UserAlias = User
local AliasDeal, alias_deal = catalog('AliasDeal', tq.Integer, {actor_id=tq.String, aliased=tq.Bool}, {
  {id=1,actor_id='shared',aliased=false}, {id=2,actor_id='shared',aliased=true},
})
local alias_user = schema.UserAlias:with_namespace(schema)
local alias_reference = alias_deal.aliased:choose(
  alias_user.id.key[1]:inverse(alias_deal.actor_id), user.id.key[1]:inverse(alias_deal.actor_id)
)
local alias_count = AliasDeal:count{by=alias_reference}
local alias_groups = alias_reference:image{'identifier'}
query('alias_group', alias_groups, {identifier=alias_groups.identifier,total=alias_count}, true)

local report = tq.use('fixture_grouped_report').build
local function roles(input)
  local actor = input:case{
    {input.variant:eq('user'), user.id.key[1]:inverse(input.actor_id)},
    {input.variant:eq('bot'), bot.id.key[1]:inverse(input.actor_id)},
  }
  return {buyer=actor, seller=actor}
end
local cube = report(Deal, schema, roles, {'buyer','seller'},
  {{},{'buyer'},{'seller'},{'buyer','seller'}},
  {total=function(input,key) return input:count{by=key} end})
local function label(role)
  return role:eq(tq.unit):choose(tq.unit, role:with_namespace(schema).identifier)
end
query('actor_cube', cube, {
  buyer=label(cube.buyer), seller=label(cube.seller), level=cube.level, total=cube.total,
  buyer_kind=cube.buyer.bot_type, seller_kind=cube.seller.bot_type,
}, true)
local ranked = reference:top{by=deal.id.key[1],limit=1}
query('ranked_actors', Deal, {identifier=deal.id.key[1],actor=ranked,kind=ranked.bot_type})
local position = deal.id.key[1]:row_number{partition_by=reference,order_by=deal.id.key[1]}
query('actor_positions', Deal, {identifier=deal.id.key[1],position=position})

local Visit, visit = catalog('Visit', tq.Integer, {actor_id=tq.String | nil, variant=tq.String}, {
  {id=1,actor_id='shared',variant='user'},
  {id=2,actor_id='shared',variant='bot'},
  {id=3,actor_id='shared',variant='user'},
  {id=4,variant='user'},
  {id=5,variant='bot'},
})
local user_ref = user.id.key[1]:inverse(visit.actor_id)
local bot_ref = bot.id.key[1]:inverse(visit.actor_id)
local visitor = Visit:case{
  {visit.variant:eq('user'), user_ref},
  {visit.variant:eq('bot'), bot_ref},
}
local previous = visitor:lag{order_by=visit.id.key[1]}
query('compare_references', Visit, {
  identifier=visit.id.key[1], same=user_ref:eq(bot_ref), different=user_ref:ne(bot_ref),
  is_user=visitor:eq(user_ref),
})
query('lag_references', Visit, {
  identifier=visit.id.key[1], previous=previous, previous_is_bot=previous:is(Bot),
})
query('uniq_references', tq.Unit, {value=visitor:uniq()})

local visitors = visitor:image{'actor'}
query('visitor_counts', visitors, {
  identifier=visitors.actor, kind=visitors.actor.bot_type, visits=Visit:count{by=visitor},
}, true)
