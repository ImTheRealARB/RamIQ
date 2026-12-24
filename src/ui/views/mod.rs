//! One file per page. A page only reads `App` and calls its methods; it never talks to Windows.

pub(super) mod autopilot;
pub(super) mod history;
pub(super) mod memory;
pub(super) mod startup;
pub(super) mod system;
