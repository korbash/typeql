//! Support remains symbolic at the Lua boundary, including physical parameters.
use super::*;
impl Graph {
    pub(super) fn support(&mut self,record:&Value)->Result<()> {self.product_value(record)}
}
