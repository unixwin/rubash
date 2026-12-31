x=b
i=0
while (( i < 3 )); do
  (( ++i ))
  (
    set -m
    (
      outer() {
        local x=$1
        inner() {
          local v=$x
          set -T
          trap 'echo "DEBUG:$?:$x" >&2' DEBUG
          {
            x+=z
            printf '%s ' "82:$x:$1:$#" >&2
            (( n % 2 ))
          } 2>&1 >out
          echo "fd:$?"
          cat out
          trap - DEBUG
        }
        inner a "$x"
        echo "fn:$?:$x"
      }
      outer a b
    ) &
    wait -f "$!"
    echo "wait:$?"
  )
  if [[ $x = b* ]]; then continue; fi
  x+=a
done
echo "end:$?:$x"
