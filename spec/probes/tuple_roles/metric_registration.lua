local _, _, _, triple, pair = tq.use("tuple_role_probes").build()
local namespace = tq.file_namespace("metrics")
namespace.Triple = triple:image()
namespace.Pair = pair:image()
namespace.Triple:with_namespace(namespace).score = 1
namespace.Pair:with_namespace(namespace).score = 2
