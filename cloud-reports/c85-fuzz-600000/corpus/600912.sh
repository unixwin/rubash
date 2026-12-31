x=by
trap 'echo "EXIT:$?:$x" >&2' EXIT
i=0
while (( i < 2 )); do
  (( ++i ))
  if (( i > 1 )); then continue; fi
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      (
        set -m
        (
          (( n+=1 ))
          printf '%s\0' "25:$x:$v"
          :
          exit "$?"
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
      return 3
    }
    inner "$x" next || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer ab "$x"
  echo "iter:$?:$i"
done
