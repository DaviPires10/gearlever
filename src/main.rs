fn main() {
    // Behave like a normal Unix program when output is piped to `head`.
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }

    let args: Vec<String> = std::env::args().collect();

    if gearlever::cli::is_cli_invocation(&args) {
        std::process::exit(gearlever::cli::run(&args));
    }

    let version = env!("CARGO_PKG_VERSION");
    let code = gearlever::ui::run(args, version);
    std::process::exit(i32::from(code.get()));
}
