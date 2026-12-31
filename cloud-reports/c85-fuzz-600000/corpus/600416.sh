x=b
case "$x" in
  a*|b*)
    {
      (
        (
          outer() {
            local x=$1
            inner() {
              local v=$x
              if [[ $x = a* ]]; then
                set -T
                trap 'echo "DEBUG:$?:$x"' DEBUG
                (( n+=1 ))
                printf '<%s>\n' "7:$?:$x" >&2
                (exit 7)
                trap - DEBUG
              else
                echo "no:$x"
              fi
              return 0
            }
            ! inner a "$x"
            echo "fn:$?:$x"
          }
          outer ab "$x"
          exit 0
        ) &
        wait
        echo "wait:$?"
      )
    } >>out 2>&1
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
