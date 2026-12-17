#[cfg(feature = "termux-provider")]
fn main() {
    if let Err(error) = sdt_cli::run_termux() {
        eprintln!("錯誤：{error}");
        std::process::exit(1);
    }
}

#[cfg(not(feature = "termux-provider"))]
fn main() {
    if let Err(error) = sdt_cli::run() {
        eprintln!("錯誤：{error}");
        std::process::exit(1);
    }
}
