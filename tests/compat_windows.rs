#[path = "compat_windows/bash_shim_tests.rs"]
mod bash_shim_tests;

#[path = "compat_windows/c_stub_regressions.rs"]
mod c_stub_regressions;

#[path = "compat_windows/console_window_gate.rs"]
mod console_window_gate;

#[path = "compat_windows/dual_layer_etc_fallback_regressions.rs"]
mod dual_layer_etc_fallback_regressions;

#[path = "compat_windows/ms_stopbleed_regressions.rs"]
mod ms_stopbleed_regressions;

#[path = "compat_windows/native_tmpdir_prefix.rs"]
mod native_tmpdir_prefix;

#[path = "compat_windows/winux_purge_s3_shell_root_bridge_regressions.rs"]
mod winux_purge_s3_shell_root_bridge_regressions;
