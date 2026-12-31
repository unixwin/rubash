x=a
for ((i=1;i<=2;i++)); do
  (
    set -m
    (
      outer() {
        local x=$1
        inner() {
          local x=$1
          set -T
          trap 'echo "DEBUG:$?:$x" >&2' DEBUG
          x+=z
          printf '%s ' "18:$x:$1:$#"
          [[ $x = a* ]]
          trap - DEBUG
        }
        ! inner "$@"
        echo "fn:$?:$x"
      }
      outer a b
      exit "$?"
    ) &
    wait "$!"
    echo "wait:$?"
  )
  if (( i > 1 )); then break; fi
  :
done
echo "end:$?:$x"
