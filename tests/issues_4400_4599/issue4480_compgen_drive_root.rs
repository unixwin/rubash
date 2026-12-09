//! Issue rubash#4480: `compgen -f C:/Win` produced no candidates on
//! Windows because `path_completion_base("C:/Win")` stripped the root
//! slash and returned `("C:", "C:/")`, which is drive-relative rather
//! than the drive root `C:/`.

use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_rubash");

#[test]
fn issue4480_compgen_file_completes_drive_root_prefix() {
    #[cfg(windows)]
    {
        let out = Command::new(BIN)
            .args(["-c", "compgen -f C:/Win"])
            .stdin(Stdio::null())
            .output()
            .expect("run rubash");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(0), "stderr: {stderr}");
        assert!(
            stdout
                .lines()
                .any(|line| line.eq_ignore_ascii_case("C:/Windows")),
            "expected C:/Windows in compgen -f C:/Win output, got: {stdout}"
        );
    }

    #[cfg(not(windows))]
    {
        let dir = std::env::temp_dir().join(format!("rubash-4480-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let drive_dir = dir.join("C:");
        std::fs::create_dir_all(&drive_dir).expect("create C: dir");
        std::fs::write(drive_dir.join("Windows"), "").expect("create Windows file");

        let out = Command::new(BIN)
            .args(["-c", "compgen -f C:/Win"])
            .current_dir(&dir)
            .stdin(Stdio::null())
            .output()
            .expect("run rubash");
        let _ = std::fs::remove_dir_all(&dir);

        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(0), "stderr: {stderr}");
        assert_eq!(stdout, "C:/Windows\n");
    }
}
