x=b
trap 'echo "ERR:$?:$x" >&2' ERR
[[ -n $x ]] && {
  for i in 1 2 3; do
    x+=a
    printf '%s\n' "57:$?:$x" >&2
    echo "err:$x" >&2
    if (( i > 1 )); then break; fi
  done
} || echo "fallback:$?"
trap - ERR
