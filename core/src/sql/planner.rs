//! The planner of SQL from cell plans and recovery records (architecture
//! §3.10, consolidation step 7). Each gate of step 7 moves one kind of plan
//! node here and deletes its branch in the previous compiler; the route is
//! static by the kind of the node.
pub(crate) mod reads;
