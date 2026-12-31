x=by
[[ -n $x ]] && {
  v=$(
    trap 'echo "EXIT:$?:$x" >&2' EXIT
    x+=z
    printf '<%s>\n' "95:$x:$v" >&2
    :
  )
  echo "sub:$?:$v"
} || echo "fallback:$?"
exit "$?"
