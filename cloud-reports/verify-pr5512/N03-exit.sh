trap 'echo parent' EXIT
(trap 'echo child' EXIT; trap 'local' INT; exit 7)
