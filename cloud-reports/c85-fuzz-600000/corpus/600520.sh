x=a
i=0
while (( i < 3 )); do
  (( ++i ))
  echo "iter:$?:$i"
  trap 'echo "EXIT:$?:$x" >&2' EXIT
  [[ $x = a* ]] && {
    (
      (
        outer() {
          local x=$1
          inner() {
            local v=$x
            x+=z
            printf '%s ' "90:$x:$v"
            (( n % 2 ))
            return "$?"
          }
          ! inner "$@"
          echo "fn:$?:$x"
        }
        outer bx
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
  } || echo "fallback:$?"
  if (( i > 1 )); then break; fi
done
echo "end:$?:$x"
