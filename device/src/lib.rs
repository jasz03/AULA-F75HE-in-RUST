//! Safe access to the keyboard: reads, verified writes, backup and restore.

mod backup;
mod hid;
mod mock;
mod session;
mod transport;

pub use backup::{Backup, BackupError};
pub use hid::{HidKeyboard, aula_hub_running};
pub use mock::MockKeyboard;
pub use session::{Error, Session, WriteReport};
pub use transport::Transport;
