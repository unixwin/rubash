x=ax
case "$x" in
  a*|b*)
    (
      (
        set -T
        trap 'echo "RETURN:$?:$x" >&2' RETURN
        [[ -n $x ]] && {
          {
            read -r v
            printf '%s\0' "89:$x:$i:$j"
            false
          } 2>&1 >out <<<"in-$x"
          echo "fd:$?"
          cat out
        } || echo "fallback:$?"
        trap - RETURN
        exit 3
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
