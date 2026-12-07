local probes = tq.use("sql_role_path_probes")
tq.use("sql_role_path_fields", {only = {"id"}})
return probes.build("references")
