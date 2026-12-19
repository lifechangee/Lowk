#![windows_subsystem = "windows"]

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--purge-user-data") {
        std::process::exit(lowk_app::datadir::purge_cli());
    }
    if args.iter().any(|a| a == "--selfcheck-m2") {
        std::process::exit(lowk_app::m2::selfcheck::main(&args));
    }
    if args.iter().any(|a| a == "--selfcheck-audio") {
        std::process::exit(lowk_app::audio_selfcheck::main(&args));
    }
    if args.iter().any(|a| a == "--selfcheck-soak") {
        std::process::exit(lowk_app::soak::main(&args));
    }
    lowk_app::run();
}
