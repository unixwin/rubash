x=a
i=0
until (( i >= 3 )); do
  (( ++i ))
  for j in a b; do
    if (( i == 2 )); then break 2; fi
    (
      set -m
      (
        outer() {
          local x=$1
          inner() {
            local v=$x
            {
              printf '%s\n' "22:$x:$v"
              false
            } 3>out 2>&1 >&3
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
            return 0
          }
          ! inner "$@"
          echo "fn:$?:$x"
        }
        outer a b
        exit "$?"
      ) &
      wait -f %+
      echo "wait:$?"
    )
    x+=a
  done
done
