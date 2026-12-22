#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux::run;

#[cfg(not(target_os = "linux"))]
fn main() {}

#[cfg(target_os = "linux")]
fn main() {
    run();
}
