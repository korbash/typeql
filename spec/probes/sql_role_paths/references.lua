local probes = tq.use("sql_role_path_probes")
tq.use("sql_role_path_fields", {only = {"identifier"}})
return probes.build("references")
