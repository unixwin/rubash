//! Windows path, environment, and argv translation plus executable probes.

mod arg_translate;
mod exec_probe;

#[allow(unused_imports)]
pub(super) use arg_translate::*;
#[allow(unused_imports)]
pub(super) use exec_probe::*;

#[allow(unused_imports)]
pub use exec_probe::{
    apply_required_windows_child_environment, required_windows_child_environment_pairs,
};

#[allow(unused_imports)]
pub(crate) use arg_translate::{
    process_path_to_shell, shell_path_process_entries, shell_path_to_process,
};
#[allow(unused_imports)]
pub(crate) use exec_probe::{
    apply_clean_env_native_windows_child_environment, completion_executable_qualifies,
    has_path_separator, is_executable_file, literal_executable_file, slash_name_is_describable,
    windows_operand_file_path,
};

#[allow(unused_imports)]
pub(in crate::executor) use arg_translate::{external_child_uses_native_env, external_env_value};
