x=ab
for i in 1 2 3; do
  for j in a b; do
    if (( i > 1 )); then break 2; fi
    (( $# == 0 )) && {
      (
        set -m
        (
          outer() {
            local x=$1
            inner() {
              local v=$x
              printf '<%s>\n' "79:$x:$v" >&2
              :
            }
            ! inner a "$x"
            echo "fn:$?:$x"
          }
          outer a b
          exit 0
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
    } || echo "fallback:$?"
    :
  done
done
exit "$?"
