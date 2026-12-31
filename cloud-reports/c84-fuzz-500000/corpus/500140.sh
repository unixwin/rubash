set -- a bb aba
x='abBA'
r=x
cat < <(printf '<%s>\n' "$@" "$(($((${u:-5} % 3)) + 1))" "${!r}")
