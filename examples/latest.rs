use std::time::Duration;

fn main() {
    let pkgs: Vec<String> = std::env::args().skip(1).collect();
    if pkgs.is_empty() {
        eprintln!("usage: latest [--pre] <package>...");
        std::process::exit(2);
    }
    let pre = pkgs.first().map(|p| p == "--pre").unwrap_or(false);
    let pkgs = if pre { pkgs[1..].to_vec() } else { pkgs };

    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build();
    for p in &pkgs {
        match pyup::latest(&agent, p, pre) {
            Ok(v) => println!("{p}: {v}"),
            Err(e) => {
                eprintln!("{p}: {e}");
                std::process::exit(1);
            }
        }
    }
}
