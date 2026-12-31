trap 'echo unintended-exit' EXIT
trap - EXIT
trap 'echo unintended-return' RETURN
f() { :; }
f
printf 'after=%s\n' "${BASH_TRAPSIG-unset}"
exit 19
