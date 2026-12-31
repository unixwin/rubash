x=a
set -T
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
i=0
while (( i < 3 )); do
  (( ++i ))
  for j in a b; do
    if (( i == 2 )); then continue 2; fi
    outer() {
      local x=$1
      inner() {
        local x=$1
        v=$(
          printf '%s\n' "8:$x"
          [[ $x = a* ]]
        )
        echo "sub:$?:$v"
        return 3
      }
      inner b && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer a b
    :
  done
done
trap - DEBUG
