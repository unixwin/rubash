x=a
! false && {
  for i in 1 2 3; do
    :
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        trap 'echo "ERR:$?:$x"' ERR
        {
          read -r v
          (( n+=1 ))
          printf '<%s>\n' "30:$x"
          (exit 6)
        } 2>&1 >out <<<"in-$x"
        echo "fd:$?"
        cat out
        trap - ERR
        return 3
      }
      inner b
      echo "fn:$?:$x"
    }
    outer a b
    if (( i > 1 )); then break; fi
  done
} || echo "fallback:$?"
