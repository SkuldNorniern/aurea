//! __TITLE__ on the desktop. `aurea run` runs it and restarts it on every change.

use __LIB__::{App, theme};
use aurea::AureaResult;
use aurea::app::{run, set_identity};

fn main() -> AureaResult<()> {
    set_identity(aurea::identity!());
    let mut app = App::default();
    run(theme(), move |ui, width, height| app.frame(ui, width, height))
}
