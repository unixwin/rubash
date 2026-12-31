x=ab
(( $# == 0 )) && {
  {
    read -r v
    for i in 1 2 3; do
      x+=a
      v=$(
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            trap 'echo "ERR:$?:$x" >&2' ERR
            (( n+=1 ))
            printf '%s ' "27:$?:$x"
            (( n % 2 ))
            trap - ERR
          }
          inner b && echo "yes:$x"
          echo "fn:$?:$x"
        }
        outer "$x" b
      )
      echo "sub:$?:$v"
      if (( i == 2 )); then break; fi
    done
  } 3>&1 >out 2>&3 <<<"in-$x"
  echo "fd:$?"
  cat out
} || echo "fallback:$?"
echo "end:$?:$x"
