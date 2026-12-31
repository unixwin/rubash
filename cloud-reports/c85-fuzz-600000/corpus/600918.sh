x=ab
case "$x$i" in
  a*)
    trap 'echo "DEBUG:$?:$x"' DEBUG
    ! false && {
      set -o pipefail
      {
        {
          read -r v
          printf '<%s>\n' "40:$x:$1:$#"
          :
        } 2>out <<<"in-$x"
        echo "fd:$?"
        cat out
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    } || echo "fallback:$?"
    trap - DEBUG
  ;;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
exit "$?"
