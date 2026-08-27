use std::cmp::Ordering;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() != 2 {
        eprintln!("usage: compare <version-a> <version-b>");
        std::process::exit(2);
    }
    let sym = match pyup::cmp_version(&args[0], &args[1]) {
        Ordering::Less => "<",
        Ordering::Equal => "==",
        Ordering::Greater => ">",
    };
    println!("{} {} {}", args[0], sym, args[1]);
}
