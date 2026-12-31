x=b
[[ -n $x ]] && {
  for ((i=1;i<=3;i++)); do
    for j in a b; do
      if (( i == 2 )); then continue 2; fi
      outer() {
        local x=$1
        inner() {
          local x=$1
          (
            set -m
            (
              v=$(
                (( n+=1 ))
                printf '<%s>\n' "53:$x"
                :
              )
              echo "sub:$?:$v"
              exit "$?"
            ) &
            wait -n -p who
            echo "wait:$?:${who:+set}"
          )
          return 0
        }
        inner "$@" || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer "$x" b
      :
    done
  done
} || echo "fallback:$?"
exit "$?"
