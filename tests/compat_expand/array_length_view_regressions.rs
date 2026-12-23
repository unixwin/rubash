//! `${#name[@]}` / `${#name[sub]}` read through a per-name parsed view of the
//! array storage. Every write to the name must drop that view, so each
//! script reads, writes through a different door, and reads again. Expected
//! output is GNU bash 5.3.20's for the same script.

use std::process::Command;

fn check(script: &str, expected: &str) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env("LC_ALL", "C.UTF-8")
        .output()
        .expect("run rubash");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(stderr, "", "stderr of {script}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        expected,
        "stdout of {script}"
    );
}

#[test]
fn indexed_lengths_follow_every_write() {
    check(
        "a=(x yy); n() { echo \"${#a[@]} ${#a} ${#a[1]} ${#a[-1]}\"; }; n; \
         a+=(zzz); n; a[1]=four; n; ((a[5]=12345)); n; unset 'a[-1]'; n; \
         read -a a <<<'qq r'; n; mapfile -t a <<<$'l\\nlonger'; n; \
         printf -v 'a[1]' %s ab; n; read 'a[3]' <<<read; n; a=scalar; n",
        "2 1 2 2\n3 1 2 3\n3 1 4 3\n4 1 4 5\n3 1 4 3\n2 2 1 1\n\
         2 1 6 6\n2 1 2 2\n3 1 2 4\n3 6 2 4\n",
    );
}

#[test]
fn assoc_lengths_follow_every_write() {
    check(
        "declare -A m=([k]=ab); n() { echo \"${#m[@]} ${#m} ${#m[k]}\"; }; n; \
         m[0]=xyz; n; m[k]+=c; n; m+=([j]=1); n; ((m[i]=7)); n; \
         unset 'm[0]'; n; printf -v 'm[0]' %s pp; n; read 'm[r]' <<<v; n; \
         m=([z]=1); n",
        "1 0 2\n2 3 2\n2 3 3\n3 3 3\n4 3 3\n3 0 3\n4 2 3\n5 2 3\n1 0 0\n",
    );
}

#[test]
fn lengths_through_namerefs_locals_and_subshells() {
    check(
        "a=(1 22 333); declare -n r=a; echo ${#r[@]} ${#r[*]}; r+=(4444); echo ${#r[@]}; \
         f() { local a=(l); echo ${#a[@]} ${#r[@]}; a+=(m n); echo ${#a[@]} ${#r[@]}; }; f; \
         echo ${#a[@]}; (a+=(5); echo ${#a[@]} ${#r[@]}); echo ${#a[@]} ${#r[@]}; \
         declare -A m=([x]=1); declare -n s=m; echo ${#s[@]}; s[y]=2; echo ${#s[@]} ${#m[@]}",
        "3 3\n4\n1 1\n3 3\n4\n5 5\n4 4\n1\n2 2\n",
    );
}
