//! What cargo runs INSTEAD of the compiler when a build was not started by forge (`forge_decide::DOOR`).
//! It answers cargo's questions by the real compiler and refuses everything else, with the way out.
//! WARNING: never let a build through on a variable: forge lifts the door by an empty `RUSTC_WRAPPER`, so a build of
//! forge never reaches this program.
fn main() {
    let mut words = std::env::args_os().skip(1);
    let compiler = words.next();
    let rest: Vec<_> = words.collect();
    let said: Vec<String> = rest.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    if let Some(c) = compiler.filter(|_| forge_decide::only_asks(&said)) {
        match std::process::Command::new(&c).args(&rest).status() {
            Ok(st) => std::process::exit(st.code().unwrap_or(forge_decide::REFUSED)),
            Err(e) => eprintln!("{}: {} did not start: {e}", forge_decide::DOOR, c.to_string_lossy()),
        }
    } else {
        eprintln!("{}", forge_decide::DOOR_REFUSAL);
    }
    std::process::exit(forge_decide::REFUSED);
}
