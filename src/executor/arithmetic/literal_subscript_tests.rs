use super::literal_decimal_subscript;

#[test]
fn decimal_literals_are_their_own_value() {
    assert_eq!(literal_decimal_subscript("0"), Some(0));
    assert_eq!(literal_decimal_subscript("1"), Some(1));
    assert_eq!(literal_decimal_subscript(" 42 "), Some(42));
    assert_eq!(
        literal_decimal_subscript("170141183460469231731687303715884105727"),
        Some(i128::MAX)
    );
}

#[test]
fn everything_else_takes_the_full_path() {
    // Octal spellings, signs, names, expansions, quotes, empty.
    assert_eq!(literal_decimal_subscript("010"), None);
    assert_eq!(literal_decimal_subscript("00"), None);
    assert_eq!(literal_decimal_subscript("-1"), None);
    assert_eq!(literal_decimal_subscript("+1"), None);
    assert_eq!(literal_decimal_subscript("i"), None);
    assert_eq!(literal_decimal_subscript("$i"), None);
    assert_eq!(literal_decimal_subscript("1+1"), None);
    assert_eq!(literal_decimal_subscript(""), None);
    assert_eq!(literal_decimal_subscript("  "), None);
    assert_eq!(literal_decimal_subscript("0x10"), None);
}
