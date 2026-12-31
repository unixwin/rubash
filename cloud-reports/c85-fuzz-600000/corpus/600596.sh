x=a
outer() {
  local x=$1
  inner() {
    local v=$x
    (( $# == 0 )) && {
      (
        set -m
        (
          {
            for ((i=1;i<=2;i++)); do
              for j in a b; do
                trap 'echo "ERR:$?:$x" >&2' ERR
                (( n+=1 ))
                printf '<%s>\n' "87:$x:$1:$#" >&2
                :
                trap - ERR
                if [[ $x = b* ]]; then continue 2; fi
                x+=a
              done
            done
          } 2>&1 >out
          echo "fd:$?"
          cat out
          exit "$?"
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
    } || echo "fallback:$?"
  }
  inner "$@"
  echo "fn:$?:$x"
}
outer ab "$x"
echo "end:$?:$x"
