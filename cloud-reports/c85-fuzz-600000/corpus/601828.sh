x=b
outer() {
  local x=$1
  inner() {
    local -i n=$#
    trap 'echo "RETURN:$?:$x" >&2' RETURN
    (
      set -m
      (
        ! false && {
          for ((i=1;i<=2;i++)); do
            for j in a b; do
              (( n+=1 ))
              printf '%s ' "27:$?:$x"
              [[ $x = a* ]]
              if (( i == 2 )); then continue 2; fi
              x+=a
            done
          done
        } || echo "fallback:$?"
        exit 0
      ) &
      wait -f %+
      echo "wait:$?"
    )
    trap - RETURN
    return 3
  }
  inner b && echo "yes:$x"
  echo "fn:$?:$x"
}
outer a b
exit "$?"
