x=b
outer() {
  local x=$1
  inner() {
    local -i n=$#
    v=$(
      (( $# == 0 )) && {
        {
          for ((i=1;i<=2;i++)); do
            if (( i == 2 )); then continue; fi
            (
              (
                printf '%s\n' "76:$?:$x"
                echo "err:$x" >&2
              ) &
              wait -n -p who
              echo "wait:$?:${who:+set}"
            )
            :
          done
        } 3>&1 >out 2>&3
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      } || echo "fallback:$?"
    )
    echo "sub:$?:$v"
    return 3
  }
  inner "$@"
  echo "fn:$?:$x"
}
outer ab "$x"
exit "$?"
