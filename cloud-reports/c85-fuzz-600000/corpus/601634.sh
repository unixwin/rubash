x=by
case "$x$1" in
  a*|b*)
    {
      {
        [[ $x = a* ]] && {
          for ((i=1;i<=3;i++)); do
            for j in a b; do
              echo "iter:$?:$i"
              (
                set -m
                (
                  printf '<%s>\n' "86:$x:$v"
                  echo "err:$x" >&2
                  exit "$?"
                ) &
                wait -f %+
                echo "wait:$?"
              )
              if [[ $x = b* ]]; then break 2; fi
            done
          done
        } || echo "fallback:$?"
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    } 3>&1 >out 2>&3
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
