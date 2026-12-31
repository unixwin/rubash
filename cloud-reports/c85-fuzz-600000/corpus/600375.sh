x=b
case "$x" in
  a*)
    trap 'echo "RETURN:$?:$x" >&2' RETURN
    ! false && {
      v=$(
        {
          (
            set -m
            (
              printf '%s ' "43:$x:$v" >&2
              false
              exit 0
            ) &
            wait -f %+
            echo "wait:$?"
          )
        } 2>&1 >out
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      )
      echo "sub:$?:$v"
    } || echo "fallback:$?"
    trap - RETURN
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
