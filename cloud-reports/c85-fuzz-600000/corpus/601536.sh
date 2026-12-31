x=by
[[ $x = a* ]] && {
  set -T
  trap 'echo "RETURN:$?:$x" >&2' RETURN
  {
    read -r v
    case "$x" in
      a*|b*)
        x+=z
        printf '%s ' "14:$x:$1:$#"
        echo "err:$x" >&2
      ;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
  } 3>&1 >out 2>&3 <<<"in-$x"
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
  trap - RETURN
} || echo "fallback:$?"
exit "$?"
