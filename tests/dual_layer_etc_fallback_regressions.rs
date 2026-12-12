//! Dual-layer /etc fallback contract pins (niubash#1144, rubash PR
//! #4458; CodeRabbit Major adjudication 2026-12-09, items 6-7).
//!
//! The dual-layer install contract is:
//!   * READS of /etc files fall back per-file to the read-only
//!     machine layer when the user layer lacks the file;
//!   * WRITES never resolve through the fallback — a redirect that
//!     names a machine-only /etc path must create the file on the
//!     USER layer, never truncate the shared machine file;
//!   * the machine root survives the background respawn boundary, so
//!     a background job resolves /etc exactly like the foreground.
//!
//! With a shell root configured, absolute paths are logical paths
//! inside the virtual tree, so the scripts and their result files
//! live under the user root and are named by virtual paths
//! (/scripts/…, /results/…).

use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn rubash_command() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rubash"));
    command
        .env_remove("WINUXSH_ROOT")
        .env_remove("__RUBASH_SHELL_ROOT")
        .env_remove("__RUBASH_MACHINE_SHELL_ROOT");
    command
}

struct Layers {
    base: PathBuf,
    user: PathBuf,
    machine: PathBuf,
}

fn layers(tag: &str) -> Layers {
    let base = std::env::temp_dir().join(format!("rubash-dual-layer-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let user = base.join("user");
    let machine = base.join("machine");
    fs::create_dir_all(user.join("etc")).expect("user etc");
    fs::create_dir_all(user.join("scripts")).expect("user scripts");
    fs::create_dir_all(user.join("results")).expect("user results");
    fs::create_dir_all(machine.join("etc")).expect("machine etc");
    Layers {
        base,
        user,
        machine,
    }
}

fn run_script(layers: &Layers, name: &str, body: &str) -> std::process::Output {
    fs::write(layers.user.join("scripts").join(name), body).expect("write script");
    rubash_command()
        .current_dir(&layers.base)
        .env(
            "__RUBASH_SHELL_ROOT",
            layers.user.to_string_lossy().into_owned(),
        )
        .env(
            "__RUBASH_MACHINE_SHELL_ROOT",
            layers.machine.to_string_lossy().into_owned(),
        )
        .arg(format!("/scripts/{name}"))
        .output()
        .expect("run script")
}

fn result(layers: &Layers, name: &str) -> Vec<u8> {
    fs::read(layers.user.join("results").join(name)).expect("result written")
}

// Item 6: `printf changed > /etc/profile` with the file present ONLY
// in the machine layer must create the override on the user layer;
// the shared machine file keeps its bytes.
#[test]
fn dual_layer_redirect_to_machine_only_etc_file_creates_on_user_layer() {
    let layers = layers("redirect-writes-user");
    fs::write(layers.machine.join("etc").join("profile"), b"# machine\n").expect("machine profile");

    let output = run_script(&layers, "write.sh", "printf 'changed\\n' > /etc/profile\n");
    assert!(
        output.status.success(),
        "script failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read(layers.user.join("etc").join("profile")).expect("user-layer file created"),
        b"changed\n",
        "the redirect must create the file on the user layer"
    );
    assert_eq!(
        fs::read(layers.machine.join("etc").join("profile")).expect("machine profile intact"),
        b"# machine\n",
        "the machine layer is read-only: its file must not be truncated"
    );
    let _ = fs::remove_dir_all(&layers.base);
}

// Read side of the contract: a machine-only /etc file is readable
// from a script (here via `source`) exactly as if it were local.
#[test]
fn dual_layer_read_of_machine_only_etc_file_falls_back() {
    let layers = layers("read-falls-back");
    fs::write(
        layers.machine.join("etc").join("profile"),
        b"LAYER=from-machine\n",
    )
    .expect("machine profile");

    let output = run_script(
        &layers,
        "read.sh",
        "source /etc/profile\nprintf '%s' \"$LAYER\" > /results/result.txt\n",
    );
    assert!(
        output.status.success(),
        "script failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(result(&layers, "result.txt"), b"from-machine");
    let _ = fs::remove_dir_all(&layers.base);
}

// Item 7: a background (respawned) job must resolve /etc through the
// same fallback — the machine root is fork-inherited state.
#[test]
fn dual_layer_background_job_resolves_machine_only_etc_file() {
    let layers = layers("background-respawn");
    fs::write(
        layers.machine.join("etc").join("profile"),
        b"LAYER=from-machine\n",
    )
    .expect("machine profile");

    let output = run_script(
        &layers,
        "bg.sh",
        "{ source /etc/profile; printf '%s' \"$LAYER\" > /results/bg-result.txt; } &\nwait\n",
    );
    assert!(
        output.status.success(),
        "script failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        result(&layers, "bg-result.txt"),
        b"from-machine",
        "background respawn lost the machine root: /etc fallback differs from the foreground"
    );
    let _ = fs::remove_dir_all(&layers.base);
}
