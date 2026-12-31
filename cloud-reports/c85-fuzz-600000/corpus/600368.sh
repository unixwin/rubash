x=a
for i in 1 2 3; do
  x+=a
  (
    set -m
    (
      trap 'echo "DEBUG:$?:$x"' DEBUG
      [[ -n $x ]] && {
        outer() {
          local x=$1
          inner() {
            local v=$x
            x+=z
            printf '%s\n' "90:$x:$i:$j"
            echo "err:$x" >&2
            return 3
          }
          ! inner "$x" next
          echo "fn:$?:$x"
        }
        outer ab "$x"
      } || echo "fallback:$?"
      trap - DEBUG
      exit 3
    ) &
    wait %1
    echo "wait:$?"
  )
  if (( i > 1 )); then break; fi
done
