x=ab
v=$(
  trap 'echo "ERR:$?:$x" >&2' ERR
  {
    read -r v
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        (
          set -m
          (
            (( n+=1 ))
            printf '%s ' "88:$?:$x" >&2
            (( n % 2 ))
          ) &
          wait -f %+
          echo "wait:$?"
        )
        return 0
      }
      ! inner a "$x"
      echo "fn:$?:$x"
    }
    outer "$x" b
  } 2>&1 >out <<<"in-$x"
  echo "fd:$?"
  cat out
  trap - ERR
)
echo "sub:$?:$v"
exit "$?"
