local probes = tq.namespace("display_id_probes")

function probes.users(fields, storage, key_name, mode)
    fields.User = tq.dimension()
    local user = fields.User:with_namespace(fields)
    user:declare(key_name, tq.Integer, {inverse = true})
    user:declare("label", tq.String | nil)
    if mode == "distinct" then
        user:declare("id", tq.Integer, {inverse = true})
    elseif mode == "tuple" then
        user.id = tq.tuple{label = user.label, serial = user[key_name]}
    elseif mode == "nullable" then
        user.id = user.label
    end

    local records = fields.User:materialized_as{
        database = "fixture", table = "DISPLAY_ID_USER", key = {"UID"},
    }
    records.UID = user[key_name]
    records.LABEL = user.label
    if mode == "distinct" then records.ID = user.id end
    storage.Users = records
    user:require_storage{from = {records}}
    return user
end

function probes.report(fields, storage, output, key_name, active)
    fields.Visit = tq.dimension()
    local visit = fields.Visit:with_namespace(fields)
    visit:declare("seq", tq.Integer, {inverse = true})
    visit:declare("user", fields.User)
    if active then visit:declare("active", active | nil) end
    local records = fields.Visit:materialized_as{
        database = "fixture", table = "DISPLAY_ID_VISIT", key = {"SEQ"},
    }
    records.SEQ = visit.seq
    records.UID = visit.user:with_namespace(fields)[key_name]
    if active then records.ACTIVE = visit.active:with_namespace(fields).uid end
    storage.Visits = records
    visit:require_storage{from = {records}}
    local out = fields.Visit:with_namespace(output)
    out.seq = visit.seq
    return visit, out
end
