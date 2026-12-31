x=ax
(
  (
    [[ -n $x ]] && {
      case "$x$i" in
        a|b?)
          {
            read -r v
            trap 'echo "EXIT:$?:$x"' EXIT
            x+=z
            printf '%s ' "29:$x:$1:$#"
            false
          } &>out <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
        ;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    } || echo "fallback:$?"
    exit 3
  ) &
  wait
  echo "wait:$?"
)
exit "$?"
