x=b
set -T
trap 'echo "DEBUG:$?:$x"' DEBUG
(( $# == 0 )) && {
  {
    read -r v
    outer() {
      local x=$1
      inner() {
        local v=$x
        v=$(
          printf '<%s>\n' "76:$x:$i:$j"
          (( n % 2 ))
        )
        echo "sub:$?:$v"
        return 3
      }
      inner b || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer ab "$x"
  } 3>out 2>&1 >&3 <<<"in-$x"
  echo "fd:$?"
  cat out
} || echo "fallback:$?"
trap - DEBUG
