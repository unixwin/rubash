x=ab
i=0
until (( i >= 2 )); do
  (( ++i ))
  if (( i == 2 )); then continue; fi
  {
    (
      (
        if [[ -n $x ]]; then
          outer() {
            local x=$1
            inner() {
              local x=$1
              case "$x$1" in
                a|b?)
                  (( n+=1 ))
                  printf '%s\0' "94:$x:$1:$#" >&2
                  echo "err:$x" >&2
                ;;&
                b*|*a) echo "also:$?:$x" ;&
                *) echo "other:$x" ;;
              esac
              return 0
            }
            ! inner "$@"
            echo "fn:$?:$x"
          }
          outer bx
        else
          echo "no:$x"
        fi
        exit 3
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
  :
done
echo "end:$?:$x"
