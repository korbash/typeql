
local names = tq.namespace('sql.image_projection_inverse')
tq.use(names)
names.Event = tq.dimension{key = tq.Integer}
local Event = names.Event:with_namespace(names)
Event.identifier = Event.id.key[1]
Event:declare('project_id', tq.String|nil)
Event:declare('token', tq.String|nil)
Event:declare('requested_project', tq.String|nil)
Event:declare('requested_token', tq.String|nil)
local stored = names.Event:materialized_as{database='fixture',table='image_projection_events'}
stored.ID = Event.id.key[1]
stored.PROJECT_ID = Event.project_id
stored.TOKEN = Event.token
stored.REQUESTED_PROJECT = Event.requested_project
stored.REQUESTED_TOKEN = Event.requested_token
names.EVENTS = stored
names.Event:require_storage{from = {names.EVENTS}}

local key = tq.tuple(Event.project_id, Event.token)
names:with_fields_in(names).Result = key:image{'project','token'}
local Result = names.Result:with_namespace(names)
Result.identifier = tq.tuple{project=Result.project, token=Result.token}
Result.has_token = Result.token:is_not()
local target = tq.tuple{project=Event.requested_project, token=Event.requested_token}
local out = Event:with_namespace(tq.namespace('sql.image_projection_inverse.output'))
out.identifier = Event.id.key[1]
out.exists = Result.identifier:inverse(target):is_not()
Event.device = Result.identifier:inverse(target)
out.project = Event.device.project
out.token = Event.device.token
out.has_token = Event.device.has_token

-- The named tuple sorts roles lexicographically, so these roles reverse the
-- underlying order of the positional key as well as changing its names.
Result.reversed = tq.tuple{a_token=Result.token, z_project=Result.project}
local reversed = tq.tuple{a_token=Event.requested_token, z_project=Event.requested_project}
out.reversed_project = Result.reversed:inverse(reversed).project

Result.extended = tq.tuple{a_project=Result.project, b_token=Result.token, c_again=Result.token, marker='known'}
local marker = Event.id.key[1]:eq(2):choose('wrong', 'known')
local extended = tq.tuple{a_project=Event.requested_project, b_token=Event.requested_token,
  c_again=Event.requested_token, marker=marker}
out.extended_exists = Result.extended:inverse(extended):is_not()
