//! Regression tests for rubash#4660:
//! `cmd > "$(mktemp)" 2>&1`, `&> word`, `&>> word`, and `>> word 2>&1` must
//! expand the redirect target word only once, not twice (once for fd 1 and
//! again for the synthesized `redirect_err_append` mirror).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_DIR_ID: AtomicUsize = AtomicUsize::new(0);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let id = NEXT_DIR_ID.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("rubash_{prefix}_{}_{}", std::process::id(), id));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run_rubash_in(dir: &Path, script: &str) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .current_dir(dir)
        .env_remove("BASH_ENV")
        .env_remove("ENV")
        .arg("-c")
        .arg(script)
        .output()
        .expect("spawn rubash");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn issue4660_mktemp_and_counter_expand_once_for_combined_and_dup() {
    let dir = TempDirGuard::new("issue4660_basic");
    let (code, stdout, stderr) = run_rubash_in(
        dir.path(),
        r#"
mkdir t
echo a > "$(mktemp t/q.XXXXXX)" 2>&1
echo "files=$(ls t | wc -l | tr -d ' ')"

k=0
for i in 1 2 3; do echo a > "log.$((++k))" 2>&1; done
echo "k=$k" log.*

m=0
echo b >> "app.$((++m))" 2>&1
echo c &> "amp.$((++m))"
echo d &>> "ampapp.$((++m))"
echo "m=$m" app.* amp.* ampapp.*
"#,
    );
    assert_eq!(code, 0, "stderr={stderr:?}");
    assert_eq!(
        stdout,
        "files=1\nk=3 log.1 log.2 log.3\nm=3 app.1 amp.2 ampapp.3\n"
    );
    assert!(stderr.is_empty(), "stderr={stderr:?}");
}

#[test]
fn issue4660_builtins_compounds_functions_pipelines_and_exec_expand_once() {
    let dir = TempDirGuard::new("issue4660_forms");
    let (code, stdout, stderr) = run_rubash_in(
        dir.path(),
        r#"
k=0
true > "t.$((++k))" 2>&1
[[ 1 -eq 1 ]] > "b.$((++k))" 2>&1
> "r.$((++k))" 2>&1
{ echo grp; } > "g.$((++k))" 2>&1
(echo sub) > "s.$((++k))" 2>&1
if true; then echo iff; fi > "i.$((++k))" 2>&1
case x in x) echo cas;; esac > "c.$((++k))" 2>&1
fn1() { echo fun; }
fn1 > "fn.$((++k))" 2>&1
echo pip > "p.$((++k))" 2>&1 | cat
(exec > "ex.$((++k))" 2>&1; echo exout)
echo "k=$k"
ls -1 | sort
"#,
    );
    assert_eq!(code, 0, "stderr={stderr:?}");
    assert_eq!(
        stdout,
        "k=7\nb.2\nc.6\nex.8\nfn.7\ng.4\ni.5\np.8\nr.3\ns.5\nt.1\n"
    );
    assert!(stderr.is_empty(), "stderr={stderr:?}");
}

#[test]
fn issue4660_distinct_stdout_and_stderr_redirects_still_expand_independently() {
    let dir = TempDirGuard::new("issue4660_sep");
    let (code, stdout, stderr) = run_rubash_in(
        dir.path(),
        r#"
k=0
echo a > "sep.$((++k))" 2> "sep.$((++k))"
echo "k=$k" sep.*
"#,
    );
    assert_eq!(code, 0, "stderr={stderr:?}");
    assert_eq!(stdout, "k=2 sep.1 sep.2\n");
    assert!(stderr.is_empty(), "stderr={stderr:?}");
}
