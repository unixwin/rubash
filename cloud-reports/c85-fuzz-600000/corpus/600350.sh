x=a
(
  (
    trap 'echo "EXIT:$?:$x"' EXIT
    {
      for ((i=1;i<=2;i++)); do
        x+=a
        outer() {
          local x=$1
          inner() {
            local x=$1
            (( n+=1 ))
            printf '<%s>\n' "66:$?:$x"
            (( n % 2 ))
            return 0
          }
          ! inner "$@"
          echo "fn:$?:$x"
        }
        outer bx
        if (( i > 1 )); then continue; fi
      done
    } 3>out 2>&1 >&3
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    exit 0
  ) &
  wait -f "$!"
  echo "wait:$?"
)
