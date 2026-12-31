cat <({ printf log >&2; printf note; } 2>&1 | tr o O)
