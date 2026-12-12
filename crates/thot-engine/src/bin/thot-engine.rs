fn main() {
    if let Err(error) = thot_engine::control::engine_main() {
        eprintln!("thot-engine: {error}");
        std::process::exit(1);
    }
}
