x=by
trap 'echo "ERR:$?:$x"' ERR
for i in 1 2 3; do
  outer() {
    local x=$1
    inner() {
      local v=$x
      v=$(
        (
          (
            printf '%s\0' "81:$x:$v"
            (( n % 2 ))
            exit "$?"
          ) &
          wait -n -p who
          echo "wait:$?:${who:+set}"
        )
      )
      echo "sub:$?:$v"
    }
    inner a "$x" && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer a b
  if [[ $x = b* ]]; then break; fi
  echo "iter:$?:$i"
done
trap - ERR
