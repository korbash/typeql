local probes = tq.namespace("display_id_probes")

function probes.users(fields, storage, key_name, mode)
    fields.User = tq.dimension{key = tq.Integer}
    local user = fields.User:with_namespace(fields)
    user[key_name] = user.id.key[1]
    user:declare("label", tq.String | nil)
    if mode == "distinct" then
        user:declare("identifier", tq.Integer, {inverse = true})
    elseif mode == "tuple" then
        user.identifier = tq.tuple{label = user.label, serial = user[key_name]}
    elseif mode == "nullable" then
        user.identifier = user.label
    end

    local records = fields.User:materialized_as{
        database = "fixture", table = "DISPLAY_ID_USER", key = {"UID"},
    }
    records.UID = user.id.key[1]
    records.LABEL = user.label
    if mode == "distinct" then records.ID = user.identifier end
    storage.Users = records
    user:require_storage{from = {records}}
    return user
end

function probes.report(fields, storage, output, key_name, active)
    fields.Visit = tq.dimension{key = tq.Integer}
    local visit = fields.Visit:with_namespace(fields)
    visit.seq = visit.id.key[1]
    visit:declare("user", fields.User)
    if active then visit:declare("active", active | nil) end
    local records = fields.Visit:materialized_as{
        database = "fixture", table = "DISPLAY_ID_VISIT", key = {"SEQ"},
    }
    records.SEQ = visit.id.key[1]
    records.UID = visit.user.id.key[1]
    if active then records.ACTIVE = visit.active.id.key[1] end
    storage.Visits = records
    visit:require_storage{from = {records}}
    local out = fields.Visit:with_namespace(output)
    out.seq = visit.seq
    return visit, out
end
