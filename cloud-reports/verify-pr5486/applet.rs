//! Standalone native reproducer. Compile on the host with rustc --edition=2021.
//! Run the resulting program with one argument, the rubash binary to inspect.
use std::{env, fs, io, path::Path, process::Command};

fn main() -> io::Result<()> {
    let arg = env::args_os().nth(1).expect("supply the rubash executable");
    if arg == "--child" {
        // Read the process environment before any child shell starts.
        println!(
            "SystemRoot={} WINDIR={}",
            env::var_os("SystemRoot").is_some(),
            env::var_os("WINDIR").is_some()
        );
        return Ok(());
    }

    let shell = env::current_dir()?.join(arg);
    let dir = env::temp_dir().join(format!("pr5486-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let tools = dir.join("tools");
    fs::create_dir(&tools)?;
    let marker = tools.join("winuxcmd.exe");
    fs::copy(env::current_exe()?, &marker)?;
    fs::hard_link(&marker, tools.join("applet.exe"))?;
    fs::copy(&marker, tools.join("copy.exe"))?;

    let mut failed = false;
    for (name, line) in [
        ("relative", "env -i ./tools/applet.exe --child"),
        ("absolute", r#"env -i "$1/applet.exe" --child"#),
        ("copy", r#"env -i "$1/copy.exe" --child"#),
        ("exec", "exec -c ./tools/applet.exe --child"),
    ] {
        let output = observe(&shell, &dir, line)?;
        println!(
            "{name} stdout={:?} stderr={:?} status={:?}",
            output.stdout,
            output.stderr,
            output.status.code()
        );
        failed |= !output.status.success();
    }
    for path in [
        "case.sh",
        "tools/applet.exe",
        "tools/copy.exe",
        "tools/winuxcmd.exe",
    ] {
        fs::remove_file(dir.join(path))?;
    }
    fs::remove_dir(tools)?;
    fs::remove_dir(dir)?;
    assert!(!failed, "one or more children failed to start or run");
    Ok(())
}

fn observe(shell: &Path, dir: &Path, line: &str) -> io::Result<std::process::Output> {
    fs::write(
        dir.join("case.sh"),
        format!("export WINUXCMD_HOME=\"$1\"\n{line}\n"),
    )?;
    Command::new(shell)
        .current_dir(dir)
        .env_remove("BASH_ENV")
        .env_remove("WINUXSH_ROOT")
        .args(["--noprofile", "--norc", "case.sh"])
        .arg(dir.join("tools").to_string_lossy().replace('\\', "/"))
        .output()
}
