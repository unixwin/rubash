x=ab
(
  (
    i=0
    until (( i >= 3 )); do
      (( ++i ))
      echo "iter:$?:$i"
      {
        outer() {
          local x=$1
          inner() {
            local x=$1
            {
              read -r v
              trap 'echo "RETURN:$?:$x"' RETURN
              x+=z
              printf '%s\0' "81:$x"
              (exit 1)
              trap - RETURN
            } 3>out 2>&1 >&3 <<<"in-$x"
            echo "fd:$?"
            cat out
            return 0
          }
          ! inner "$@"
          echo "fn:$?:$x"
        }
        outer bx
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
      if (( i > 1 )); then break; fi
    done
    exit "$?"
  ) &
  wait -f "$!"
  echo "wait:$?"
)
echo "end:$?:$x"
