x=ax
case "$x$1" in
  a|b?)
    {
      read -r v
      {
        trap 'echo "ERR:$?:$x"' ERR
        for ((i=1;i<=3;i++)); do
          (
            set -m
            (
              x+=z
              printf '%s ' "79:$x:$1:$#"
              false
              exit 0
            ) &
            wait -f %+
            echo "wait:$?"
          )
          if [[ $x = b* ]]; then continue; fi
          x+=a
        done
        trap - ERR
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    } 2>&1 >out <<<"in-$x"
    echo "fd:$?"
    cat out
  ;;
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
