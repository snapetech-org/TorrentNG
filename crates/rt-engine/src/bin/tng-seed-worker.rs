//! Private pipe protocol between a local client controller and the isolated
//! seed engine. The engine needs no network, client API or writable media.
#[cfg(target_os = "linux")]
mod seed_worker;

#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    seed_worker::run()
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("The isolated seed worker requires Linux");
    std::process::exit(2)
}
