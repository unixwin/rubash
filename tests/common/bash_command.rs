use std::process::Command;

/// Match the invocation name in GNU diagnostic fixtures without rewriting
/// stderr. On Unix, Cargo otherwise supplies an absolute path as argv[0].
pub fn rubash_as_bash() -> Command {
    let command = Command::new(env!("CARGO_BIN_EXE_rubash"));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let mut command = command;
        command.arg0("bash");
        command
    }
    #[cfg(not(unix))]
    command
}
