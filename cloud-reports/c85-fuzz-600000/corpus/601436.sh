x=by
case "$x" in
  [ab]*)
    trap 'echo "EXIT:$?:$x"' EXIT
    [[ -n $x ]] && {
      printf '%s\0' "74:$x"
      :
    } || echo "fallback:$?"
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
exit "$?"
