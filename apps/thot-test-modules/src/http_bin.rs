fn main() -> std::process::ExitCode {
    thot_test_sdk::standalone::guard(thot_test_modules::http::run_cli)
}
