x=ax
case "$x$i" in
  [ab]*)
    {
      (
        set -m
        (
          set -T
          trap 'echo "RETURN:$?:$x"' RETURN
          for i in 1 2 3; do
            :
            printf '%s ' "10:$x:$v"
            :
            if (( i == 2 )); then continue; fi
          done
          trap - RETURN
        ) &
        wait -f %+
        echo "wait:$?"
      )
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ;;
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
