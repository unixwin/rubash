trap 'echo first; trap "echo second" EXIT; exit 8' EXIT
exit 6
