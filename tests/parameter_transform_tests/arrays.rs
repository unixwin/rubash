use super::*;

#[test]
fn test_parameter_transform_quotes_array_elements() {
    let dir = scratch_dir("array-quote");
    let output_path = format!("{dir}/output.txt");
    let input = format!(
        "unset arr; mapfile -t arr <<< $'two words\\nplain'; echo ${{arr[@]@Q}} > {output_path}"
    );
    let tokens = tokenize(&input);
    let ast = parse(&tokens);
    let mut executor = Executor::new();

    let result = executor.execute_ast(&ast);

    assert!(result.is_ok());
    assert_eq!(executor.last_exit_code(), 0);
    assert_eq!(
        fs::read_to_string(output_path).unwrap(),
        "'two words' 'plain'\n"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_parameter_transform_changes_array_element_case() {
    let dir = scratch_dir("array-case");
    let output_path = format!("{dir}/output.txt");
    let input = format!("arr=(AbC dEf); echo ${{arr[*]@U}} / ${{arr[@]@L}} > {output_path}");
    let tokens = tokenize(&input);
    let ast = parse(&tokens);
    let mut executor = Executor::new();

    let result = executor.execute_ast(&ast);

    assert!(result.is_ok());
    assert_eq!(executor.last_exit_code(), 0);
    assert_eq!(
        fs::read_to_string(output_path).unwrap(),
        "ABC DEF / abc def\n"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_parameter_transform_expands_prompt_array_elements() {
    let dir = scratch_dir("array-prompt");
    let output_path = format!("{dir}/output.txt");
    let input = format!(
        "USER=alice; HOSTNAME=box.example; arr=('\\u' '\\h'); \
         printf '<%s>\\n' \"${{arr[@]@P}}\" \"${{arr[0]@P}}\" > {output_path}"
    );
    let tokens = tokenize(&input);
    let ast = parse(&tokens);
    let mut executor = Executor::new();

    let result = executor.execute_ast(&ast);

    assert!(result.is_ok());
    assert_eq!(executor.last_exit_code(), 0);
    let (user, _) = super::prompt_identity(&dir);
    assert_eq!(
        fs::read_to_string(output_path).unwrap(),
        format!("<{user}>\n<box>\n<{user}>\n")
    );
    let _ = fs::remove_dir_all(&dir);
}
