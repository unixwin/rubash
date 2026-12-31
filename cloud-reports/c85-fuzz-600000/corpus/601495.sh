x=ax
outer() {
  local x=$1
  inner() {
    local -i n=$#
    i=0
    until (( i >= 2 )); do
      (( ++i ))
      for j in a b; do
        if (( i == 2 )); then continue 2; fi
        ! false && {
          (
            set -m
            (
              v=$(
                (( n+=1 ))
                printf '<%s>\n' "1:$x:$v"
                [[ $x = a* ]]
              )
              echo "sub:$?:$v"
              exit 3
            ) &
            wait -f %+
            echo "wait:$?"
          )
        } || echo "fallback:$?"
        echo "iter:$?:$i"
      done
    done
  }
  inner b || echo "caught:$?"
  echo "fn:$?:$x"
}
outer "$x" b
exit "$?"
