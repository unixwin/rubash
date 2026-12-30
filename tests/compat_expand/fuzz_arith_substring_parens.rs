//! A substring offset/length operand reaches the arithmetic evaluator with
//! its parentheses (GNU subst.c verify_substring_values). Expectations are
//! GNU bash 5.3.20 output.

use std::process::Command;

#[test]
fn substring_operand_parentheses_are_arithmetic() {
    let script = r#"
str=abcdefgh
echo "${str:(1)+(2)}"
echo "${str:1:(1)+(2)}"
echo "${str:$((1))+$((2))}"
echo "${str:$((0))+(1):$((1))+$((1))}"
echo "${str: (-3)}|${str:(-3):(2)}|${str:((1))}|${str:$((1+1))}|${str:""}"
a=(1 2 3 4 5); echo "${a[@]:(1)+(1)}"
set -- p q r s; echo "${@:(1)+(1)}"
echo "${str:()}"
echo "${str:( )}"
echo "${str:1:()}"
echo "${str:(())}"
echo "${a[@]:()}"
echo "${@:()}"
echo end
"#;
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .output()
        .expect("run rubash");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "defgh\nbcd\ndefgh\nbc\nfgh|fg|bcdefgh|cdefgh|abcdefgh\n3 4 5\nq r s\nend\n"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    let errors: Vec<&str> = stderr
        .lines()
        .map(|line| line.split_once(": line ").map_or(line, |(_, rest)| rest))
        .collect();
    assert_eq!(
        errors,
        [
            "10: str: (): arithmetic syntax error: operand expected (error token is \")\")",
            "11: str: ( ): arithmetic syntax error: operand expected (error token is \")\")",
            "12: str: (): arithmetic syntax error: operand expected (error token is \")\")",
            "13: str: (()): arithmetic syntax error: operand expected (error token is \"))\")",
            "14: a[@]: (): arithmetic syntax error: operand expected (error token is \")\")",
            "15: @: (): arithmetic syntax error: operand expected (error token is \")\")",
        ]
    );
}
