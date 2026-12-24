//! A builtin's output redirect binds its descriptor write-only, on the first
//! run of a command and on the short route its later runs take.

use std::process::Command;

fn run(name: &str, script: &str) -> String {
    let dir = std::env::temp_dir().join(format!("rubash-redir-arm-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("seed"), "a\nbb\nccc\ndddd\neeeee\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script])
        .current_dir(&dir)
        .output()
        .unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn a_read_opened_descriptor_is_not_readable_under_an_output_redirect() {
    let script = r#"exec 2<seed
for i in 1 2 3 4; do
  let 'a[$(read -r l <&2; echo ${#l})]=1' 2>out
  let 'b[$(read -r l <&2; echo ${#l})]=1' >out 2>&1
  echo "$i ${!a[*]} ${!b[*]}"
done
read -r l <&2
echo "after $l""#;
    // bash 5.3.20: every read fails, and the seed is untouched afterwards.
    assert_eq!(run("fd2", script), "1 0 0\n2 0 0\n3 0 0\n4 0 0\nafter a\n");
}

#[test]
fn a_read_opened_stdout_is_restored_after_an_output_redirect() {
    let script = r#"exec 3>&1 1<seed
for i in 1 2 3 4; do echo "$i" >out; done
read -r l <&1
echo "after $l $(<out)" >&3"#;
    assert_eq!(run("fd1", script), "after a 4\n");
}
