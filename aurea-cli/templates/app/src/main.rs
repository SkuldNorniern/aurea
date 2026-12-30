//! __TITLE__ on the desktop. `aurea run` runs it and restarts it on every change.

use aurea::AureaResult;
use aurea::app::{run, set_identity};
use __LIB__::Counter;

fn main() -> AureaResult<()> {
    set_identity(aurea::identity!());
    run(Counter::default())
}
