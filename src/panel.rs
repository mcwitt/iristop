//! Panel numbers are stable keyboard shortcuts, independent of layout order.
use std::fmt;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Panel {
    Cpu = 1,
    Memory,
    Network,
    Jobs,
    Sm,
    Hbm,
    Capacity,
    Queue,
}

impl Panel {
    pub const GRAPHS: [Self; 3] = [Self::Cpu, Self::Sm, Self::Hbm];
    pub const ALL: [Self; 8] = [
        Self::Cpu,
        Self::Memory,
        Self::Network,
        Self::Jobs,
        Self::Sm,
        Self::Hbm,
        Self::Capacity,
        Self::Queue,
    ];

    pub fn from_key(key: char) -> Option<Self> {
        let number = key.to_digit(10)?;
        Self::ALL.into_iter().find(|&p| p as u32 == number)
    }

    // Display title and accepted shown_boxes names, canonical name first.
    fn metadata(self) -> (&'static str, &'static [&'static str]) {
        match self {
            Self::Cpu => ("CPU", &["cpu"]),
            Self::Memory => ("Memory", &["mem"]),
            Self::Network => ("Network", &["net"]),
            Self::Jobs => ("Jobs", &["proc", "jobs"]),
            Self::Sm => ("SM", &["gpu0", "sm"]),
            Self::Hbm => ("HBM", &["gpu1", "hbm"]),
            Self::Capacity => ("Capacity", &["capacity"]),
            Self::Queue => ("Queue", &["queue"]),
        }
    }

    pub fn names(self) -> &'static [&'static str] {
        self.metadata().1
    }
}

impl fmt::Display for Panel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", *self as u8, self.metadata().0)
    }
}
