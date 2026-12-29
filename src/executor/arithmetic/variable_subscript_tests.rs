use super::plain_variable_subscript_index;
use crate::shell::var_table::VarTable;

fn table_with(pairs: &[(&str, &str)]) -> VarTable {
    let mut table = VarTable::default();
    for (name, value) in pairs {
        table.insert((*name).to_string(), (*value).to_string());
    }
    table
}

#[test]
fn plain_decimal_values_read_directly() {
    let table = table_with(&[
        ("i", "42"),
        ("zero", "0"),
        ("empty", ""),
        ("blank", "   "),
        ("ws", "  7  "),
    ]);
    assert_eq!(plain_variable_subscript_index("i", &table), Some(42));
    assert_eq!(plain_variable_subscript_index("zero", &table), Some(0));
    // GNU expr.c:271 subexpr on the value: empty reads as 0.
    assert_eq!(plain_variable_subscript_index("empty", &table), Some(0));
    assert_eq!(plain_variable_subscript_index("blank", &table), Some(0));
    assert_eq!(plain_variable_subscript_index("ws", &table), Some(7));
    // Unset names read as 0 (nounset off).
    assert_eq!(
        plain_variable_subscript_index("never_set_xyz", &table),
        Some(0)
    );
}

#[test]
fn doubt_falls_through_to_slow() {
    let table = table_with(&[
        ("oct", "010"),
        ("neg", "-1"),
        ("plus", "+2"),
        ("expr", "1+1"),
        ("name", "j"),
        ("hex", "0x10"),
    ]);
    // Non-decimal values keep the full evaluator (octal, signs,
    // nested expressions, recursion).
    for subscript in ["oct", "neg", "plus", "expr", "name", "hex"] {
        assert_eq!(
            plain_variable_subscript_index(subscript, &table),
            None,
            "{subscript} must stay slow"
        );
    }
    // Dynamic spellings read live state, never constant-fold.
    for subscript in ["RANDOM", "SECONDS", "LINENO", "BASHPID", "__RUBASH_X"] {
        assert_eq!(
            plain_variable_subscript_index(subscript, &table),
            None,
            "{subscript} must stay slow"
        );
    }
    // Non-name text is not a bare read.
    for subscript in ["", "i+1", "$i", "a[0]", "1", "  "] {
        assert_eq!(
            plain_variable_subscript_index(subscript, &table),
            None,
            "{subscript:?} must stay slow"
        );
    }
}
