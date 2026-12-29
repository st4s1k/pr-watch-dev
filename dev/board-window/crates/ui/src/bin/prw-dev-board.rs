use prw_dev_ui::dockpath::DockPath;

fn main() {
    let path = std::env::var("PATH").unwrap_or_default();
    let home = std::env::var("HOME").unwrap_or_default();
    let nvm_bin = std::env::var("NVM_BIN").ok();
    std::env::set_var("PATH", DockPath::fixed(&path, &home, nvm_bin.as_deref()));
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(prw_dev_ui::boardwindow::main(&args));
}
