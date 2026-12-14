mod atomic;

pub mod audit;
pub mod cert;
pub mod cgroup;
pub mod config;
pub mod dbstack;
pub mod error;
pub mod exec;
pub mod fs;
pub mod health;
pub mod history;
pub mod logs;
pub mod manager;
pub mod net;
pub mod notify;
pub mod process;
pub mod sockets;
pub mod units;
pub mod update;
pub mod webstack;

pub use config::AppConfig;
pub use error::{GuguError, Result};
pub use manager::SharedManager;

#[cfg(test)]
mod tests {
    mod cert;
    mod cgroup;
    mod config;
    mod logs;
    mod manager;
    mod process;
    pub(crate) mod support;
}
