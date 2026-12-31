x=ab
case "$x$i" in
  a*)
    set -T
    trap 'echo "RETURN:$?:$x" >&2' RETURN
    (
      (
        {
          read -r v
          i=0
          while (( i < 2 )); do
            (( ++i ))
            ! false && {
              printf '%s ' "27:$x:$v"
              (( n % 2 ))
            } || echo "fallback:$?"
            if (( i == 2 )); then break; fi
            echo "iter:$?:$i"
          done
        } 2>&1 >out <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        exit 3
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
    trap - RETURN
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
