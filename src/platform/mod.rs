#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod native;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod native;
#[cfg(windows)]
#[path = "windows.rs"]
mod native;

pub use native::*;

/// What a session needs before its worker starts.
pub struct Setup {
    /// Runs the worker while holding the machine awake, where the worker can't do that itself.
    pub wrapper: Vec<String>,
    pub lid: Option<Lid>,
    pub notes: Vec<String>,
}

#[cfg(unix)]
pub use unix::Lid;

#[cfg(unix)]
mod unix {
    /// Unix changes no saved setting, so there is nothing to remember.
    #[derive(Debug, PartialEq, Eq)]
    pub struct Lid;

    impl Lid {
        pub fn parse(text: &str) -> Option<Self> {
            (text == "held").then_some(Self)
        }
    }

    impl std::fmt::Display for Lid {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("held")
        }
    }
}
