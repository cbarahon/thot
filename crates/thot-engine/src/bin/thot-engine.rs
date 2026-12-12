fn main() {
    if let Err(error) =
        thot_engine::control::engine_main(std::sync::Arc::new(thot_provider_alpine::AlpineProvider))
    {
        eprintln!("thot-engine: {error}");
        std::process::exit(1);
    }
}
