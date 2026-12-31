x=a
set -T
trap 'echo "RETURN:$?:$x" >&2' RETURN
i=0
until (( i >= 2 )); do
  (( ++i ))
  for j in a b; do
    (
      (
        outer() {
          local x=$1
          inner() {
            local x=$1
            x+=z
            printf '<%s>\n' "94:$x"
            echo "err:$x" >&2
            return "$?"
          }
          ! inner b
          echo "fn:$?:$x"
        }
        outer bx
        exit 0
      ) &
      wait "$!"
      echo "wait:$?"
    )
    if (( i > 1 )); then continue 2; fi
    x+=a
  done
done
trap - RETURN
