use super::parse_pid_operand;

/// kill.def:192: valid_number (whitespace-padded, signed, whole
/// word) and the pid_t range (rubash#2927).
#[test]
fn pid_operands_follow_valid_number_and_the_pid_t_range() {
    assert_eq!(parse_pid_operand("42"), Some(42));
    assert_eq!(parse_pid_operand(" 42 "), Some(42));
    assert_eq!(parse_pid_operand("+7"), Some(7));
    assert_eq!(parse_pid_operand("-15"), Some(-15));
    assert_eq!(parse_pid_operand("2147483647"), Some(i32::MAX));
    assert_eq!(parse_pid_operand("2147483648"), None);
    assert_eq!(parse_pid_operand("4x"), None);
    assert_eq!(parse_pid_operand(""), None);
    assert_eq!(parse_pid_operand("%1"), None);
}
